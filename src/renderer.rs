//! Hardware-accelerated Direct3D 11 + Direct2D 1.1 + DirectWrite + DXGI Flip-Model
//! 120Hz Waitable SwapChain renderer with turbocharged single-pass HiDPI GPU cache,
//! multi-tab bar, smoothly sliding Outline sidebar, and inline Ctrl+F search bar.

use crate::pdf_engine::{
    DocumentMeta, RenderJob, RenderedTile, TileKey, SINGLE_PASS_MAX_H, SINGLE_PASS_MAX_W,
    TILE_SIZE_PX,
};
use crate::pdfium_ffi::{AnnotSubtype, MemoryProfile, SearchMatch, TextSelectionInfo};
use crate::scroll_physics::{ScrollEngine, ScrollPreset};
use crate::theme::{
    PagePaper, Rgba, ThemeMode, ThemePalette, CANVAS_MARGIN_X, HIGHLIGHT_SWATCHES,
    SCROLLBAR_HIT_WIDTH, SIDEBAR_WIDTH, TOP_BAR_HEIGHT,
};
use crate::wonder_icons::{WonderIcon, WonderIconSet};
use std::collections::{HashMap, HashSet};
use windows::core::{Interface, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_ROUNDED_RECT, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIDevice3, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, IDXGISwapChain2,
    DXGI_PRESENT, DXGI_SCALING_NONE, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

const BRAND_ICON_SIDE: u32 = 96;
const BRAND_ICON_BGRA: &[u8] = include_bytes!("../assets/brand_96.bgra");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Contents,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    ToggleOutline,
    SelectSidebarTab(SidebarTab),
    OpenFile,
    SaveDocument,
    PrintDocument,
    CycleLayoutMode,
    RotateCw,
    ToggleNotePlaceMode,
    SelectTab(usize),
    CloseTab(usize),
    ToggleSearch,
    SearchPrev,
    SearchNext,
    SearchClose,
    SearchInputFocus,
    OutlineJump { page_index: usize, y_milli: i32 },
    AnnotJump { page_index: usize, annot_index: usize },
    OpenAnnotPopover { page_index: usize, annot_index: usize },
    HighlightSelection(usize),
    HighlightAndNote,
    CopySelection,
    PopoverSetColor(usize),
    PopoverInputFocus,
    PopoverDelete,
    PopoverSaveClose,
    ConfirmSaveAndClose,
    ConfirmDiscardAndClose,
    ConfirmCancel,
    ZoomOut,
    ZoomReset,
    ZoomIn,
    FitWidth,
    PrevPage,
    NextPage,
    GoHome,
    OpenRecent(usize),
    RecentMenuOpen(usize),
    RecentMenuShowInFolder(usize),
    RecentMenuTogglePin(usize),
    RecentMenuRemove(usize),
    ToggleThemeMenu,
    SelectTheme(ThemeMode),
    SelectPagePaper(PagePaper),
    CycleTheme,
    ToggleTuningPanel,
    SelectPreset(ScrollPreset),
    SliderSmoothness,
    SliderWheelSpeed,
    SliderTouchpadGain,
    WinMinimize,
    WinMaximize,
    WinClose,
}

impl UiAction {
    pub fn tooltip(self) -> Option<&'static str> {
        match self {
            UiAction::ToggleOutline => Some("Outline & Notes (F12)"),
            UiAction::OpenFile => Some("Open Document (Ctrl + O)"),
            UiAction::SaveDocument => Some("Save (Ctrl + S)"),
            UiAction::PrintDocument => Some("Print (Ctrl + P)"),
            UiAction::ToggleNotePlaceMode => Some("Add Sticky Note (N)"),
            UiAction::ToggleSearch => Some("Find in Document (Ctrl + F)"),
            UiAction::ToggleThemeMenu => Some("Theme & Page Paper (T)"),
            UiAction::ToggleTuningPanel => Some("Scroll Physics Settings (Ctrl + ,)"),
            UiAction::GoHome => Some("Home & Recently Opened"),
            UiAction::CloseTab(_) => Some("Close Tab (Ctrl + W)"),
            UiAction::PrevPage => Some("Previous Page"),
            UiAction::NextPage => Some("Next Page"),
            UiAction::ZoomOut => Some("Zoom Out (Ctrl + -)"),
            UiAction::ZoomReset => Some("Reset Zoom 100% (Ctrl + 0)"),
            UiAction::ZoomIn => Some("Zoom In (Ctrl + +)"),
            UiAction::FitWidth => Some("Fit Width (2)"),
            UiAction::CycleLayoutMode => Some("Page Layout: Single / 2-Page / Book (V)"),
            UiAction::RotateCw => Some("Rotate 90° Clockwise (R)"),
            UiAction::WinMinimize => Some("Minimize"),
            UiAction::WinMaximize => Some("Maximize / Restore"),
            UiAction::WinClose => Some("Close Window"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct UiHitTarget {
    pub rect: D2D_RECT_F,
    pub action: UiAction,
}

pub struct TabLabel<'a> {
    pub title: &'a str,
    pub active: bool,
    pub dirty: bool,
}

pub struct SearchUiView<'a> {
    pub open: bool,
    pub query: &'a str,
    pub searching: bool,
    pub matches: &'a [SearchMatch],
    pub active_index: usize,
    pub caret_visible: bool,
}

pub struct PopoverUiView<'a> {
    pub page_index: usize,
    pub annot_index: usize,
    #[allow(dead_code)]
    pub subtype: AnnotSubtype,
    pub color_rgb: u32,
    pub text: &'a str,
    pub caret_visible: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RecentContextMenu {
    pub index: usize,
    pub x: f32,
    pub y: f32,
}

pub struct Phase3UiView<'a> {
    pub selection: Option<&'a TextSelectionInfo>,
    pub selection_dragging: bool,
    pub last_highlight_idx: usize,
    pub popover: Option<PopoverUiView<'a>>,
    pub confirm_close_label: Option<&'a str>,
    pub window_maximized: bool,
    pub active_tab_dirty: bool,
    pub fit_active: bool,
    pub home_open: bool,
    pub recent_files: &'a [std::path::PathBuf],
    pub pinned_files: &'a [String],
}

pub struct UiFrameState {
    pub theme_mode: ThemeMode,
    pub page_paper: PagePaper,
    pub zen_mode: bool,
    pub outline_open: bool,
    pub sidebar_tab: SidebarTab,
    /// Smoothly animated sidebar width (`0.0..=SIDEBAR_WIDTH`) at 120Hz!
    pub sidebar_width_cur: f32,
    pub sidebar_scroll_y: f32,
    pub sidebar_max_scroll_y: f32,
    pub theme_menu_open: bool,
    pub tuning_open: bool,
    pub note_place_mode: bool,
    pub show_fps: bool,
    pub hovered_action: Option<UiAction>,
    pub pressed_action: Option<UiAction>,
    pub scrollbar_hover: bool,
    pub scrollbar_dragging: bool,
    pub status_pill_alpha: f32,
    pub fps_smoothed: f32,
    pub status_message: Option<String>,
    pub toast_message: Option<(String, ToastKind)>,
    pub toast_alpha: f32,
    pub hit_targets: Vec<UiHitTarget>,
    pub scrollbar_thumb_rect: Option<D2D_RECT_F>,
    pub scrollbar_track_rect: Option<D2D_RECT_F>,
    pub sidebar_rect: Option<D2D_RECT_F>,
    pub popover_rect: Option<D2D_RECT_F>,
    pub minibar_rect: Option<D2D_RECT_F>,
    pub theme_popover_rect: Option<D2D_RECT_F>,
    pub tuning_popover_rect: Option<D2D_RECT_F>,
    pub status_pill_rect: Option<D2D_RECT_F>,
    pub home_scroll_y: f32,
    pub home_max_scroll_y: f32,
    pub home_rect: Option<D2D_RECT_F>,
    pub recent_menu: Option<RecentContextMenu>,
    pub recent_menu_rect: Option<D2D_RECT_F>,
}

impl UiFrameState {
    pub fn new() -> Self {
        Self {
            theme_mode: ThemeMode::Light,
            page_paper: PagePaper::White,
            zen_mode: false,
            outline_open: false,
            sidebar_tab: SidebarTab::Contents,
            sidebar_width_cur: 0.0,
            sidebar_scroll_y: 0.0,
            sidebar_max_scroll_y: 0.0,
            theme_menu_open: false,
            tuning_open: false,
            note_place_mode: false,
            show_fps: false,
            hovered_action: None,
            pressed_action: None,
            scrollbar_hover: false,
            scrollbar_dragging: false,
            status_pill_alpha: 1.0,
            fps_smoothed: 120.0,
            status_message: None,
            toast_message: None,
            toast_alpha: 0.0,
            hit_targets: Vec::with_capacity(96),
            scrollbar_thumb_rect: None,
            scrollbar_track_rect: None,
            sidebar_rect: None,
            popover_rect: None,
            minibar_rect: None,
            theme_popover_rect: None,
            tuning_popover_rect: None,
            status_pill_rect: None,
            home_scroll_y: 0.0,
            home_max_scroll_y: 0.0,
            home_rect: None,
            recent_menu: None,
            recent_menu_rect: None,
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<UiAction> {
        for t in self.hit_targets.iter().rev() {
            if x >= t.rect.left && x <= t.rect.right && y >= t.rect.top && y <= t.rect.bottom {
                return Some(t.action);
            }
        }
        None
    }

    pub fn effective_sidebar_w(&self) -> f32 {
        if self.zen_mode {
            0.0
        } else {
            self.sidebar_width_cur
        }
    }
}

struct CachedGpuTile {
    bitmap: ID2D1Bitmap1,
    bytes: usize,
    last_used_frame: u64,
    is_preview: bool,
}

pub struct GpuTileCache {
    entries: HashMap<TileKey, CachedGpuTile>,
    total_bytes: usize,
    evicted_bytes_since_trim: usize,
    budget_bytes: usize,
    max_inactive_preview_bytes: usize,
}

impl GpuTileCache {
    pub fn new() -> Self {
        let profile = MemoryProfile::detect();
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            evicted_bytes_since_trim: 0,
            budget_bytes: profile.gpu_cache_budget_bytes,
            max_inactive_preview_bytes: profile.max_inactive_preview_bytes,
        }
    }

    pub fn evicted_bytes_since_trim(&self) -> usize {
        self.evicted_bytes_since_trim
    }

    pub fn reset_evicted_bytes(&mut self) {
        self.evicted_bytes_since_trim = 0;
    }

    pub fn purge_doc(&mut self, doc_id: u64) {
        self.entries.retain(|k, v| {
            if k.doc_id == doc_id {
                self.total_bytes = self.total_bytes.saturating_sub(v.bytes);
                self.evicted_bytes_since_trim = self.evicted_bytes_since_trim.saturating_add(v.bytes);
                false
            } else {
                true
            }
        });
    }

    pub fn purge_page(&mut self, doc_id: u64, page_index: usize) {
        self.entries.retain(|k, v| {
            if k.doc_id == doc_id && k.page_index == page_index {
                self.total_bytes = self.total_bytes.saturating_sub(v.bytes);
                self.evicted_bytes_since_trim = self.evicted_bytes_since_trim.saturating_add(v.bytes);
                false
            } else {
                true
            }
        });
    }

    /// Drops heavy crisp bitmaps of inactive tabs and caps inactive previews to `MAX_INACTIVE_PREVIEW_BYTES`
    /// so opening 10+ PDFs never fills VRAM with stale previews and starves the active document.
    pub fn purge_other_docs_crisp(&mut self, active_doc_id: u64) {
        self.entries.retain(|k, v| {
            if k.doc_id != active_doc_id && !v.is_preview {
                self.total_bytes = self.total_bytes.saturating_sub(v.bytes);
                self.evicted_bytes_since_trim = self.evicted_bytes_since_trim.saturating_add(v.bytes);
                false
            } else {
                true
            }
        });
        let mut inactive_preview_bytes: usize = self
            .entries
            .iter()
            .filter(|(k, v)| k.doc_id != active_doc_id && v.is_preview)
            .map(|(_, v)| v.bytes)
            .sum();
        while inactive_preview_bytes > self.max_inactive_preview_bytes {
            let victim = self
                .entries
                .iter()
                .filter(|(k, v)| k.doc_id != active_doc_id && v.is_preview)
                .min_by_key(|(_, v)| v.last_used_frame)
                .map(|(&k, _)| k);
            let Some(k) = victim else {
                break;
            };
            if let Some(removed) = self.entries.remove(&k) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                self.evicted_bytes_since_trim =
                    self.evicted_bytes_since_trim.saturating_add(removed.bytes);
                inactive_preview_bytes = inactive_preview_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    /// Drops all heavy crisp bitmaps (used when window is minimized), keeping only tiny previews.
    pub fn purge_all_crisp(&mut self) {
        self.entries.retain(|_, v| {
            if !v.is_preview {
                self.total_bytes = self.total_bytes.saturating_sub(v.bytes);
                self.evicted_bytes_since_trim = self.evicted_bytes_since_trim.saturating_add(v.bytes);
                false
            } else {
                true
            }
        });
    }

    pub fn keys_snapshot(&self) -> HashSet<TileKey> {
        self.entries.keys().copied().collect()
    }

    pub fn insert(
        &mut self,
        key: TileKey,
        bitmap: ID2D1Bitmap1,
        bytes: usize,
        frame: u64,
        active_doc_id: Option<u64>,
    ) {
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
            self.evicted_bytes_since_trim = self.evicted_bytes_since_trim.saturating_add(old.bytes);
        }
        // When a fresh crisp full-page render arrives for this page, immediately discard
        // stale zoom-level crisp copies of the same page so zooming never multiplies VRAM usage.
        if !key.is_preview && key.tile_col == 0 && key.tile_row == 0 {
            self.entries.retain(|k, v| {
                if k.doc_id == key.doc_id
                    && k.page_index == key.page_index
                    && !v.is_preview
                    && k.scale_milli != key.scale_milli
                {
                    self.total_bytes = self.total_bytes.saturating_sub(v.bytes);
                    self.evicted_bytes_since_trim =
                        self.evicted_bytes_since_trim.saturating_add(v.bytes);
                    false
                } else {
                    true
                }
            });
        }
        self.total_bytes += bytes;
        self.entries.insert(
            key,
            CachedGpuTile {
                bitmap,
                bytes,
                last_used_frame: frame,
                is_preview: key.is_preview,
            },
        );
        self.evict_if_needed(active_doc_id, key);
    }

    fn get_touch(&mut self, key: &TileKey, frame: u64) -> Option<ID2D1Bitmap1> {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_used_frame = frame;
            Some(entry.bitmap.clone())
        } else {
            None
        }
    }

    /// Finds the best full-page fallback bitmap already in VRAM for `page_index`:
    /// prefers the nearest-scale crisp single-pass bitmap (zero blur during smooth zoom!)
    /// and falls back to any preview bitmap if no full-page crisp render exists yet.
    fn find_best_full_page_fallback(
        &mut self,
        doc_id: u64,
        page_index: usize,
        desired_scale_milli: u32,
        frame: u64,
    ) -> Option<ID2D1Bitmap1> {
        let mut best_crisp: Option<(TileKey, u32)> = None;
        let mut best_preview: Option<TileKey> = None;

        for (&k, v) in &self.entries {
            if k.doc_id != doc_id || k.page_index != page_index {
                continue;
            }
            if !v.is_preview && k.tile_col == 0 && k.tile_row == 0 {
                // Only consider full-page single-pass bitmaps (heuristic: check if no sibling tile (1,0)/(0,1))
                let has_sibling = self.entries.contains_key(&TileKey {
                    tile_col: 1,
                    ..k
                }) || self.entries.contains_key(&TileKey {
                    tile_row: 1,
                    ..k
                });
                if !has_sibling {
                    let dist = k.scale_milli.abs_diff(desired_scale_milli);
                    if best_crisp.map_or(true, |(_, bd)| dist < bd) {
                        best_crisp = Some((k, dist));
                    }
                }
            } else if v.is_preview {
                if best_preview.map_or(true, |bk| k.scale_milli > bk.scale_milli) {
                    best_preview = Some(k);
                }
            }
        }

        if let Some((k, _)) = best_crisp {
            return self.get_touch(&k, frame);
        }
        if let Some(k) = best_preview {
            return self.get_touch(&k, frame);
        }
        None
    }

    fn evict_if_needed(&mut self, active_doc_id: Option<u64>, protected_key: TileKey) {
        while self.total_bytes > self.budget_bytes && self.entries.len() > 1 {
            // Always evict inactive-document tiles (including their previews) before touching
            // anything belonging to the active document, and never evict the just-inserted tile.
            let victim = self
                .entries
                .iter()
                .filter(|(&k, _)| k != protected_key)
                .min_by_key(|(&k, v)| {
                    let is_active_doc = active_doc_id.is_some_and(|aid| k.doc_id == aid);
                    (is_active_doc, v.is_preview, v.last_used_frame)
                })
                .map(|(&k, _)| k);
            if let Some(k) = victim {
                if let Some(removed) = self.entries.remove(&k) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                    self.evicted_bytes_since_trim =
                        self.evicted_bytes_since_trim.saturating_add(removed.bytes);
                }
            } else {
                break;
            }
        }
    }
}

pub struct Renderer {
    _d3d_device: ID3D11Device,
    d3d_ctx: ID3D11DeviceContext,
    dxgi_device3: Option<IDXGIDevice3>,
    d2d_factory: ID2D1Factory1,
    d2d_device: ID2D1Device,
    ctx: ID2D1DeviceContext,
    swap_chain: IDXGISwapChain2,
    waitable_object: HANDLE,
    target_bitmap: Option<ID2D1Bitmap1>,
    brand_bitmap: Option<ID2D1Bitmap1>,

    dwrite: IDWriteFactory,
    font_ui: IDWriteTextFormat,
    font_ui_bold: IDWriteTextFormat,
    font_tab: IDWriteTextFormat,
    font_tab_bold: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_note: IDWriteTextFormat,
    font_hero: IDWriteTextFormat,
    font_epub_body: IDWriteTextFormat,
    font_epub_h1: IDWriteTextFormat,
    font_epub_h2: IDWriteTextFormat,
    font_epub_h3: IDWriteTextFormat,
    font_epub_quote: IDWriteTextFormat,
    font_epub_meta: IDWriteTextFormat,
    brush: ID2D1SolidColorBrush,
    wonder_icons: WonderIconSet,

    pub width_px: u32,
    pub height_px: u32,
    pub dpi_scale: f32,
    pub frame_counter: u64,
    pub cache: GpuTileCache,
    recent_thumbs: std::collections::HashMap<String, Option<ID2D1Bitmap1>>,
    epub_bitmaps: std::collections::HashMap<(u64, String), ID2D1Bitmap1>,
}

impl Renderer {
    pub fn new(hwnd: HWND, width_px: u32, height_px: u32, dpi_scale: f32) -> Result<Self, String> {
        unsafe {
            let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut d3d_device: Option<ID3D11Device> = None;
            let mut d3d_ctx: Option<ID3D11DeviceContext> = None;

            let hr = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                Some(&mut d3d_ctx),
            );
            if hr.is_err() {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    None,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&feature_levels),
                    D3D11_SDK_VERSION,
                    Some(&mut d3d_device),
                    None,
                    Some(&mut d3d_ctx),
                )
                .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;
            }
            let d3d_device = d3d_device.ok_or("D3D11 device is null")?;
            let d3d_ctx = d3d_ctx.ok_or("D3D11 immediate context is null")?;
            let dxgi_device: IDXGIDevice = d3d_device
                .cast()
                .map_err(|e| format!("cast IDXGIDevice: {e}"))?;
            let dxgi_device3: Option<IDXGIDevice3> = dxgi_device.cast().ok();
            let adapter = dxgi_device
                .GetAdapter()
                .map_err(|e| format!("GetAdapter: {e}"))?;
            let factory: IDXGIFactory2 = adapter
                .GetParent()
                .map_err(|e| format!("GetParent IDXGIFactory2: {e}"))?;

            let w = width_px.max(1);
            let h = height_px.max(1);
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            };

            let swap_chain1: IDXGISwapChain1 = factory
                .CreateSwapChainForHwnd(&d3d_device, hwnd, &desc, None, None)
                .map_err(|e| format!("CreateSwapChainForHwnd: {e}"))?;
            let swap_chain: IDXGISwapChain2 = swap_chain1
                .cast()
                .map_err(|e| format!("cast IDXGISwapChain2: {e}"))?;
            let _ = swap_chain.SetMaximumFrameLatency(1);
            let waitable_object = swap_chain.GetFrameLatencyWaitableObject();

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let d2d_device = d2d_factory
                .CreateDevice(&dxgi_device)
                .map_err(|e| format!("D2D1 CreateDevice: {e}"))?;
            let ctx = d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .map_err(|e| format!("CreateDeviceContext: {e}"))?;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;

            let font_ui = create_text_format(&dwrite, "Segoe UI Variable Text", 12.5, DWRITE_FONT_WEIGHT_NORMAL)?;
            let font_ui_bold = create_text_format(&dwrite, "Segoe UI Variable Text", 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let font_tab = create_text_format(&dwrite, "Segoe UI Variable Text", 11.2, DWRITE_FONT_WEIGHT_NORMAL)?;
            let font_tab_bold = create_text_format(&dwrite, "Segoe UI Variable Text", 11.2, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let font_small = create_text_format(&dwrite, "Segoe UI Variable Text", 11.0, DWRITE_FONT_WEIGHT_MEDIUM)?;
            let font_note = create_wrapped_text_format(&dwrite, "Segoe UI Variable Text", 12.5, DWRITE_FONT_WEIGHT_NORMAL)?;
            let font_hero = create_text_format(&dwrite, "Segoe UI Variable Display", 24.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let font_epub_body = create_wrapped_text_format(&dwrite, "Georgia", 13.5, DWRITE_FONT_WEIGHT_NORMAL)?;
            let font_epub_h1 = create_wrapped_text_format(&dwrite, "Georgia", 21.0, DWRITE_FONT_WEIGHT_BOLD)?;
            let font_epub_h2 = create_wrapped_text_format(&dwrite, "Georgia", 17.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let font_epub_h3 = create_wrapped_text_format(&dwrite, "Georgia", 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let font_epub_quote = create_wrapped_text_format(&dwrite, "Georgia", 12.8, DWRITE_FONT_WEIGHT_NORMAL)?;
            let font_epub_meta = create_text_format(&dwrite, "Segoe UI Variable Text", 10.0, DWRITE_FONT_WEIGHT_NORMAL)?;

            let brush = ctx
                .CreateSolidColorBrush(&Rgba::hex(0x000000, 1.0).to_d2d(), None)
                .map_err(|e| format!("CreateSolidColorBrush: {e}"))?;

            let brand_bitmap = {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    ..Default::default()
                };
                ctx.CreateBitmap(
                    D2D_SIZE_U {
                        width: BRAND_ICON_SIDE,
                        height: BRAND_ICON_SIDE,
                    },
                    Some(BRAND_ICON_BGRA.as_ptr() as *const std::ffi::c_void),
                    BRAND_ICON_SIDE * 4,
                    &props,
                )
                .ok()
            };

            let wonder_icons = WonderIconSet::new(&d2d_factory);

            let mut renderer = Self {
                _d3d_device: d3d_device,
                d3d_ctx,
                dxgi_device3,
                d2d_factory,
                d2d_device,
                ctx,
                swap_chain,
                waitable_object,
                target_bitmap: None,
                brand_bitmap,
                dwrite,
                font_ui,
                font_ui_bold,
                font_tab,
                font_tab_bold,
                font_small,
                font_note,
                font_hero,
                font_epub_body,
                font_epub_h1,
                font_epub_h2,
                font_epub_h3,
                font_epub_quote,
                font_epub_meta,
                brush,
                wonder_icons,
                width_px: w,
                height_px: h,
                dpi_scale: dpi_scale.max(1.0),
                frame_counter: 0,
                cache: GpuTileCache::new(),
                recent_thumbs: std::collections::HashMap::new(),
                epub_bitmaps: std::collections::HashMap::new(),
            };
            renderer.bind_swapchain_target()?;
            Ok(renderer)
        }
    }

    pub fn waitable_handle(&self) -> HANDLE {
        self.waitable_object
    }

    pub fn purge_epub_doc(&mut self, doc_id: u64) {
        self.epub_bitmaps.retain(|(id, _), _| *id != doc_id);
    }

    /// Reclaims GPU textures for inactive EPUB tabs to keep VRAM/RAM minimal on 4 GB machines.
    pub fn purge_other_epub_docs(&mut self, keep_doc_id: u64) {
        self.epub_bitmaps.retain(|(id, _), _| *id == keep_doc_id);
    }

    /// Reclaims released Direct2D/D3D11/DXGI internal texture pools back to Windows RAM.
    /// Call only at safe idle/tab-switch/minimize points so 120Hz scrolling is never impacted.
    pub fn trim_gpu_memory(&mut self) {
        unsafe {
            self.d2d_device.ClearResources(0);
            self.d3d_ctx.Flush();
            if let Some(ref dxgi3) = self.dxgi_device3 {
                dxgi3.Trim();
            }
        }
        self.cache.reset_evicted_bytes();
    }

    pub fn viewport_dips(&self) -> (f32, f32) {
        (
            self.width_px as f32 / self.dpi_scale,
            self.height_px as f32 / self.dpi_scale,
        )
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32, dpi_scale: f32) -> Result<(), String> {
        let w = width_px.max(1);
        let h = height_px.max(1);
        self.dpi_scale = dpi_scale.max(1.0);
        if w == self.width_px && h == self.height_px {
            unsafe {
                self.ctx.SetDpi(96.0 * self.dpi_scale, 96.0 * self.dpi_scale);
            }
            return Ok(());
        }
        self.width_px = w;
        self.height_px = h;

        unsafe {
            self.ctx.SetTarget(None);
            self.target_bitmap = None;
            self.swap_chain
                .ResizeBuffers(
                    0,
                    w,
                    h,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
                )
                .map_err(|e| format!("ResizeBuffers: {e}"))?;
        }
        self.bind_swapchain_target()
    }

    fn bind_swapchain_target(&mut self) -> Result<(), String> {
        unsafe {
            let back_buf: IDXGISurface = self
                .swap_chain
                .GetBuffer(0)
                .map_err(|e| format!("GetBuffer(0): {e}"))?;

            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0 * self.dpi_scale,
                dpiY: 96.0 * self.dpi_scale,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };

            let target = self
                .ctx
                .CreateBitmapFromDxgiSurface(&back_buf, Some(&props))
                .map_err(|e| format!("CreateBitmapFromDxgiSurface: {e}"))?;
            self.ctx.SetTarget(&target);
            self.ctx.SetDpi(96.0 * self.dpi_scale, 96.0 * self.dpi_scale);
            self.target_bitmap = Some(target);
            Ok(())
        }
    }

    pub fn has_thumbnail(&self, key: &str) -> bool {
        self.recent_thumbs.contains_key(key)
    }

    pub fn upload_thumbnail(&mut self, key: String, width: u32, height: u32, bgra: Option<&[u8]>) {
        let Some(pixels) = bgra else {
            self.recent_thumbs.insert(key, None);
            return;
        };
        if width == 0 || height == 0 || pixels.len() < (width * height * 4) as usize {
            self.recent_thumbs.insert(key, None);
            return;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        let size = D2D_SIZE_U { width, height };
        let pitch = width * 4;
        unsafe {
            let bmp = self
                .ctx
                .CreateBitmap(size, Some(pixels.as_ptr() as *const std::ffi::c_void), pitch, &props)
                .ok();
            self.recent_thumbs.insert(key, bmp);
        }
    }

    pub fn upload_tile(&mut self, tile: RenderedTile, active_doc_id: Option<u64>) {
        // Opaque BGRA (`D2D1_ALPHA_MODE_IGNORE`) skips CPU alpha fixups and GPU alpha blend!
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        let size = D2D_SIZE_U {
            width: tile.width,
            height: tile.height,
        };
        let pitch = tile.width * 4;
        let bytes = tile.bgra_pixels.len();
        unsafe {
            if let Ok(bmp) = self.ctx.CreateBitmap(
                size,
                Some(tile.bgra_pixels.as_ptr() as *const std::ffi::c_void),
                pitch,
                &props,
            ) {
                self.cache
                    .insert(tile.key, bmp, bytes, self.frame_counter, active_doc_id);
            }
        }
    }

    /// Lightweight signature of the viewport's render plan; when unchanged during slow
    /// scrolling inside already-cached pages, we skip cloning cache keys and locking PdfWorker.
    pub fn compute_plan_signature(
        &self,
        doc: &DocumentMeta,
        scroll: &ScrollEngine,
        top_bar_h: f32,
        sidebar_w: f32,
    ) -> (u64, usize, usize, u32, bool, i32, i32) {
        let (view_w, view_h) = self.viewport_dips();
        let canvas_h = (view_h - top_bar_h).max(1.0);
        let zoom = scroll.zoom as f32;
        let inv_zoom = 1.0 / zoom.max(0.05);
        let vis_top_unscaled = (scroll.y as f32) * inv_zoom;
        let vis_bot_unscaled = ((scroll.y as f32) + canvas_h) * inv_zoom;
        let (vis_start, vis_end) = doc.visible_page_range(vis_top_unscaled, vis_bot_unscaled);
        let eff_scale = zoom * self.dpi_scale;
        let crisp_scale_milli = quantize_scale_milli(eff_scale);
        let crisp_scale = crisp_scale_milli as f32 / 1000.0;
        let max_full_w = ((doc.max_page_width_dips * crisp_scale).round() as i32).clamp(16, 16384);
        let is_tiled = max_full_w > SINGLE_PASS_MAX_W;
        let (bx, by) = if is_tiled {
            let bucket = (TILE_SIZE_PX as f32 / self.dpi_scale.max(1.0) * 0.5).max(128.0);
            (
                (scroll.x as f32 / bucket).floor() as i32,
                (scroll.y as f32 / bucket).floor() as i32,
            )
        } else {
            (0, 0)
        };
        let zooming_fast = (scroll.zoom - scroll.target_zoom).abs() > 0.04;
        let fast_scrolling = scroll.vy.abs() > 1600.0
            || scroll.vx.abs() > 1600.0
            || (scroll.target_y - scroll.y).abs() > (canvas_h as f64) * 1.1;
        let defer_crisp = zooming_fast || fast_scrolling;
        let _ = (view_w, sidebar_w);
        (
            doc.doc_id,
            vis_start,
            vis_end,
            crisp_scale_milli,
            defer_crisp,
            bx,
            by,
        )
    }

    /// Computes turbocharged background render jobs:
    /// - Single-pass full-page HiDPI up to 2600x3400px (6x-12x faster than multi-tile!)
    /// - N±1 adjacent pages prefetched at CRISP HiDPI so scrolling never blurs!
    /// - ±6 pages prefetched at lightweight 0.38x preview so fast flings never flash white!
    pub fn build_render_plan(
        &self,
        doc: &DocumentMeta,
        scroll: &ScrollEngine,
        top_bar_h: f32,
        sidebar_w: f32,
    ) -> Vec<RenderJob> {
        // Native EPUB books render directly via DirectWrite/Direct2D with zero raster tile overhead.
        if doc.epub.is_some() {
            return Vec::new();
        }
        let (view_w, view_h) = self.viewport_dips();
        let canvas_w = (view_w - sidebar_w).max(1.0);
        let canvas_h = (view_h - top_bar_h).max(1.0);
        let zoom = scroll.zoom as f32;
        let inv_zoom = 1.0 / zoom.max(0.05);

        let vis_top_unscaled = (scroll.y as f32) * inv_zoom;
        let vis_bot_unscaled = ((scroll.y as f32) + canvas_h) * inv_zoom;
        let (vis_start, vis_end) = doc.visible_page_range(vis_top_unscaled, vis_bot_unscaled);

        let eff_scale = zoom * self.dpi_scale;
        let crisp_scale_milli = quantize_scale_milli(eff_scale);
        let crisp_scale = crisp_scale_milli as f32 / 1000.0;

        let preview_scale = (0.52 * self.dpi_scale).clamp(0.45, 0.78);
        let preview_scale_milli = (preview_scale * 1000.0).round() as u32;

        let content_w_scaled = (doc.max_page_width_dips + CANVAS_MARGIN_X * 2.0) * zoom;
        let zooming_fast = (scroll.zoom - scroll.target_zoom).abs() > 0.04;
        let fast_scrolling = scroll.vy.abs() > 1600.0
            || scroll.vx.abs() > 1600.0
            || (scroll.target_y - scroll.y).abs() > (canvas_h as f64) * 1.1;
        let defer_crisp = zooming_fast || fast_scrolling;
        let mut jobs = Vec::with_capacity(48);

        // 1. Visible pages (always rasterize at 0-degree base dimensions; rotation is applied on GPU at 0 RAM cost!)
        for p_idx in vis_start..vis_end {
            let page = &doc.pages[p_idx];
            let full_w = ((page.base_width_dips * crisp_scale).round() as i32).clamp(16, 16384);
            let full_h = ((page.base_height_dips * crisp_scale).round() as i32).clamp(16, 16384);
            let use_single = full_w <= SINGLE_PASS_MAX_W && full_h <= SINGLE_PASS_MAX_H;

            if use_single && !defer_crisp {
                // Directly render 1-pass crisp HiDPI at priority 0 — no wasted preview pass first!
                jobs.push(RenderJob {
                    key: TileKey {
                        doc_id: doc.doc_id,
                        page_index: p_idx,
                        scale_milli: crisp_scale_milli,
                        tile_col: 0,
                        tile_row: 0,
                        is_preview: false,
                    },
                    full_page_w: full_w,
                    full_page_h: full_h,
                    tile_origin_x: 0,
                    tile_origin_y: 0,
                    tile_w: full_w,
                    tile_h: full_h,
                    priority: 0,
                });
            } else {
                // Deep zoom, active zoom, or high-speed fling: readable preview first, then crisp tiles
                let pw = ((page.base_width_dips * preview_scale).round() as i32).clamp(16, 1024);
                let ph = ((page.base_height_dips * preview_scale).round() as i32).clamp(16, 1440);
                jobs.push(RenderJob {
                    key: TileKey {
                        doc_id: doc.doc_id,
                        page_index: p_idx,
                        scale_milli: preview_scale_milli,
                        tile_col: 0,
                        tile_row: 0,
                        is_preview: true,
                    },
                    full_page_w: pw,
                    full_page_h: ph,
                    tile_origin_x: 0,
                    tile_origin_y: 0,
                    tile_w: pw,
                    tile_h: ph,
                    priority: 0,
                });

                if !defer_crisp {
                    let page_w_scaled = page.width_dips * zoom;
                    let page_h_scaled = page.height_dips * zoom;
                    let page_left_scaled = (content_w_scaled - page_w_scaled) * 0.5;
                    let page_top_scaled = page.y_offset_dips * zoom;

                    let page_screen_left = page_left_scaled - scroll.x as f32;
                    let page_screen_top = page_top_scaled - scroll.y as f32;

                    let clip_l = ((0.0 - page_screen_left).max(0.0) / page_w_scaled * full_w as f32) as i32;
                    let clip_r = ((canvas_w - page_screen_left).min(page_w_scaled).max(0.0) / page_w_scaled * full_w as f32).ceil() as i32;
                    let clip_t = ((0.0 - page_screen_top).max(0.0) / page_h_scaled * full_h as f32) as i32;
                    let clip_b = ((canvas_h - page_screen_top).min(page_h_scaled).max(0.0) / page_h_scaled * full_h as f32).ceil() as i32;

                    if clip_r > clip_l && clip_b > clip_t {
                        let col_start = (clip_l / TILE_SIZE_PX).max(0);
                        let col_end = ((clip_r - 1) / TILE_SIZE_PX).max(col_start);
                        let row_start = (clip_t / TILE_SIZE_PX).max(0);
                        let row_end = ((clip_b - 1) / TILE_SIZE_PX).max(row_start);

                        for row in row_start..=row_end {
                            for col in col_start..=col_end {
                                let ox = col * TILE_SIZE_PX;
                                let oy = row * TILE_SIZE_PX;
                                let tw = (full_w - ox).min(TILE_SIZE_PX);
                                let th = (full_h - oy).min(TILE_SIZE_PX);
                                if tw > 0 && th > 0 {
                                    jobs.push(RenderJob {
                                        key: TileKey {
                                            doc_id: doc.doc_id,
                                            page_index: p_idx,
                                            scale_milli: crisp_scale_milli,
                                            tile_col: col as u16,
                                            tile_row: row as u16,
                                            is_preview: false,
                                        },
                                        full_page_w: full_w,
                                        full_page_h: full_h,
                                        tile_origin_x: ox,
                                        tile_origin_y: oy,
                                        tile_w: tw,
                                        tile_h: th,
                                        priority: 1,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Adjacent N+1, N-1 CRISP HiDPI prefetch (zero blur when scrolling sequentially!)
        if !defer_crisp {
            let adj_candidates = [vis_end, vis_start.saturating_sub(1)];
            for &p_idx in &adj_candidates {
                if p_idx >= doc.pages.len() || (p_idx >= vis_start && p_idx < vis_end) {
                    continue;
                }
                let page = &doc.pages[p_idx];
                let full_w = ((page.width_dips * crisp_scale).round() as i32).clamp(16, 16384);
                let full_h = ((page.height_dips * crisp_scale).round() as i32).clamp(16, 16384);
                if full_w <= SINGLE_PASS_MAX_W && full_h <= SINGLE_PASS_MAX_H {
                    jobs.push(RenderJob {
                        key: TileKey {
                            doc_id: doc.doc_id,
                            page_index: p_idx,
                            scale_milli: crisp_scale_milli,
                            tile_col: 0,
                            tile_row: 0,
                            is_preview: false,
                        },
                        full_page_w: full_w,
                        full_page_h: full_h,
                        tile_origin_x: 0,
                        tile_origin_y: 0,
                        tile_w: full_w,
                        tile_h: full_h,
                        priority: 2,
                    });
                }
            }
        }

        // 3. ±4 pages lightweight preview prefetch so rapid flings never hit blank paper
        let pre_start = vis_start.saturating_sub(4);
        let pre_end = (vis_end + 4).min(doc.pages.len());
        for p_idx in pre_start..pre_end {
            if p_idx >= vis_start && p_idx < vis_end {
                continue;
            }
            let page = &doc.pages[p_idx];
            let pw = ((page.width_dips * preview_scale).round() as i32).clamp(16, 1024);
            let ph = ((page.height_dips * preview_scale).round() as i32).clamp(16, 1440);
            jobs.push(RenderJob {
                key: TileKey {
                    doc_id: doc.doc_id,
                    page_index: p_idx,
                    scale_milli: preview_scale_milli,
                    tile_col: 0,
                    tile_row: 0,
                    is_preview: true,
                },
                full_page_w: pw,
                full_page_h: ph,
                tile_origin_x: 0,
                tile_origin_y: 0,
                tile_w: pw,
                tile_h: ph,
                priority: 3,
            });
        }

        jobs
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_frame(
        &mut self,
        doc: Option<&DocumentMeta>,
        tabs: &[TabLabel<'_>],
        search: &SearchUiView<'_>,
        p3: &Phase3UiView<'_>,
        scroll: &ScrollEngine,
        dm_active: bool,
        ui: &mut UiFrameState,
    ) {
        self.frame_counter += 1;
        let frame = self.frame_counter;
        let palette = ThemePalette::for_mode(ui.theme_mode);
        let (view_w, view_h) = self.viewport_dips();
        let top_h = if ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
        let sidebar_w = ui.effective_sidebar_w();

        ui.hit_targets.clear();
        ui.scrollbar_thumb_rect = None;
        ui.scrollbar_track_rect = None;
        ui.sidebar_rect = None;
        ui.popover_rect = None;
        ui.minibar_rect = None;
        ui.theme_popover_rect = None;
        ui.tuning_popover_rect = None;
        ui.status_pill_rect = None;
        ui.home_rect = None;
        ui.recent_menu_rect = None;

        unsafe {
            self.ctx.BeginDraw();
            self.ctx.Clear(Some(&palette.canvas_bg.to_d2d()));

            if !p3.home_open {
                if let Some(doc) = doc {
                    self.draw_document(
                        doc, search, p3, scroll, dm_active, ui, &palette, sidebar_w, view_w, view_h,
                        top_h, frame,
                    );
                    self.draw_scrollbar(scroll, ui, &palette, view_w, view_h, top_h);
                    self.draw_status_pill(doc, p3, scroll, ui, &palette, sidebar_w, view_w, view_h);
                } else {
                    self.draw_welcome(p3, ui, &palette, sidebar_w, view_w, view_h, top_h);
                }
            } else {
                self.draw_welcome(p3, ui, &palette, sidebar_w, view_w, view_h, top_h);
            }

            if sidebar_w > 1.0 && !ui.zen_mode {
                self.draw_outline_sidebar(doc, scroll, ui, &palette, sidebar_w, view_h, top_h);
            }

            if !ui.zen_mode {
                self.draw_top_bar(
                    doc,
                    tabs,
                    search.open,
                    p3,
                    scroll,
                    ui,
                    &palette,
                    view_w,
                    top_h,
                );
            }

            // Floating Mini-Bar (only on finalized selection, never obscuring selected text)
            if let (Some(doc), Some(sel)) = (doc, p3.selection) {
                if !p3.selection_dragging && p3.popover.is_none() {
                    self.draw_floating_minibar(
                        doc,
                        sel,
                        p3.last_highlight_idx,
                        scroll,
                        ui,
                        &palette,
                        sidebar_w,
                        view_w,
                        view_h,
                        top_h,
                    );
                }
            }

            // Inline Non-Blocking Note Popover
            if let (Some(doc), Some(ref pop)) = (doc, &p3.popover) {
                self.draw_note_popover(
                    doc, pop, scroll, ui, &palette, sidebar_w, view_w, view_h, top_h,
                );
            }

            if search.open && doc.is_some() {
                self.draw_search_bar(search, ui, &palette, view_w, top_h);
            }

            if let Some(label) = p3.confirm_close_label {
                self.draw_confirm_close_banner(label, ui, &palette, sidebar_w, view_w, top_h);
            }

            if ui.theme_menu_open {
                self.draw_theme_popover(ui, &palette, view_w, top_h);
            }

            if ui.tuning_open {
                self.draw_tuning_popover(scroll, ui, &palette, view_w, top_h);
            }

            if let Some(menu) = ui.recent_menu {
                self.draw_recent_context_menu(menu, p3, ui, &palette, view_w, view_h, top_h);
            }

            self.draw_toast_pill(ui, &palette, sidebar_w, view_w, view_h);

            if ui.recent_menu.is_none() && ui.pressed_action.is_none() {
                self.draw_action_tooltip(ui, &palette, view_w, view_h);
            }

            let _ = self.ctx.EndDraw(None, None);
            let _ = self.swap_chain.Present(1, DXGI_PRESENT(0));
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_document(
        &mut self,
        doc: &DocumentMeta,
        search: &SearchUiView<'_>,
        p3: &Phase3UiView<'_>,
        scroll: &ScrollEngine,
        dm_active: bool,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        sidebar_w: f32,
        view_w: f32,
        view_h: f32,
        top_h: f32,
        frame: u64,
    ) {
        let zoom = scroll.zoom as f32;
        let inv_zoom = 1.0 / zoom.max(0.05);
        let canvas_h = (view_h - top_h).max(1.0);

        let vis_top = (scroll.y as f32) * inv_zoom;
        let vis_bot = ((scroll.y as f32) + canvas_h) * inv_zoom;
        let (vis_start, vis_end) = doc.visible_page_range(vis_top, vis_bot);

        let eff_scale = zoom * self.dpi_scale;
        let crisp_scale_milli = quantize_scale_milli(eff_scale);
        let crisp_scale = crisp_scale_milli as f32 / 1000.0;
        let is_moving = scroll.is_moving() || dm_active;

        self.ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: sidebar_w,
                top: top_h,
                right: view_w,
                bottom: view_h,
            },
            D2D1_ANTIALIAS_MODE_ALIASED,
        );

        let effective_ivory = ui.page_paper == PagePaper::Ivory || ui.theme_mode == ThemeMode::WarmPaper;
        let rot = doc.rotation_quadrants & 3;

        for p_idx in vis_start..vis_end {
            let page = &doc.pages[p_idx];
            let pw = page.width_dips * zoom;
            let ph = page.height_dips * zoom;
            let left = sidebar_w + (CANVAS_MARGIN_X + page.x_offset_dips) * zoom - scroll.x as f32;
            let top = top_h + page.y_offset_dips * zoom - scroll.y as f32;
            let page_rect = D2D_RECT_F {
                left,
                top,
                right: left + pw,
                bottom: top + ph,
            };

            // Zero-RAM GPU rotation around page center when rotated 90/180/270 deg.
            let mut prev_rot_transform = Matrix3x2::default();
            let draw_rect = if rot != 0 {
                self.ctx.GetTransform(&mut prev_rot_transform);
                let cx = left + pw * 0.5;
                let cy = top + ph * 0.5;
                let rot_m = match rot {
                    1 => Matrix3x2 { M11: 0.0, M12: 1.0, M21: -1.0, M22: 0.0, M31: cx + cy, M32: cy - cx },
                    2 => Matrix3x2 { M11: -1.0, M12: 0.0, M21: 0.0, M22: -1.0, M31: 2.0 * cx, M32: 2.0 * cy },
                    _ => Matrix3x2 { M11: 0.0, M12: -1.0, M21: 1.0, M22: 0.0, M31: cx - cy, M32: cy + cx },
                };
                self.ctx.SetTransform(&rot_m);
                let bw = page.base_width_dips * zoom;
                let bh = page.base_height_dips * zoom;
                D2D_RECT_F {
                    left: cx - bw * 0.5,
                    top: cy - bh * 0.5,
                    right: cx + bw * 0.5,
                    bottom: cy + bh * 0.5,
                }
            } else {
                page_rect
            };
            let d_left = draw_rect.left;
            let d_top = draw_rect.top;
            let d_pw = draw_rect.right - draw_rect.left;
            let d_ph = draw_rect.bottom - draw_rect.top;

            if let Some(ref epub) = doc.epub {
                self.draw_epub_page(
                    doc.doc_id,
                    epub,
                    p_idx,
                    draw_rect,
                    zoom,
                    effective_ivory,
                );
            } else {
                self.set_color(if effective_ivory {
                    Rgba::hex(0xF8F2E4, 1.0)
                } else {
                    palette.page_bg
                });
                self.ctx.FillRectangle(&draw_rect, &self.brush);

                let full_w = ((page.base_width_dips * crisp_scale).round() as i32).clamp(16, 16384);
                let full_h = ((page.base_height_dips * crisp_scale).round() as i32).clamp(16, 16384);
                let use_single = full_w <= SINGLE_PASS_MAX_W && full_h <= SINGLE_PASS_MAX_H;

                let exact_single_key = TileKey {
                    doc_id: doc.doc_id,
                    page_index: p_idx,
                    scale_milli: crisp_scale_milli,
                    tile_col: 0,
                    tile_row: 0,
                    is_preview: false,
                };

                if use_single {
                    if let Some(bmp) = self.cache.get_touch(&exact_single_key, frame) {
                        self.draw_page_bitmap(&bmp, draw_rect, is_moving);
                    } else if let Some(fb) = self.cache.find_best_full_page_fallback(
                        doc.doc_id,
                        p_idx,
                        crisp_scale_milli,
                        frame,
                    ) {
                        self.draw_page_bitmap(&fb, draw_rect, is_moving);
                    }
                } else {
                    // Draw nearest cached full-page bitmap underneath first so zoom transitions stay sharp!
                    if let Some(fb) = self.cache.find_best_full_page_fallback(
                        doc.doc_id,
                        p_idx,
                        crisp_scale_milli,
                        frame,
                    ) {
                        self.draw_page_bitmap(&fb, draw_rect, is_moving);
                    }
                    let cols = (full_w + TILE_SIZE_PX - 1) / TILE_SIZE_PX;
                    let rows = (full_h + TILE_SIZE_PX - 1) / TILE_SIZE_PX;
                    for row in 0..rows {
                        let oy = row * TILE_SIZE_PX;
                        let th = (full_h - oy).min(TILE_SIZE_PX);
                        let tile_top = d_top + (oy as f32 / full_h as f32) * d_ph;
                        let tile_bot = d_top + ((oy + th) as f32 / full_h as f32) * d_ph;
                        if rot == 0 && (tile_bot < top_h || tile_top > view_h) {
                            continue;
                        }
                        for col in 0..cols {
                            let ox = col * TILE_SIZE_PX;
                            let tw = (full_w - ox).min(TILE_SIZE_PX);
                            let tile_left = d_left + (ox as f32 / full_w as f32) * d_pw;
                            let tile_right = d_left + ((ox + tw) as f32 / full_w as f32) * d_pw;
                            if rot == 0 && (tile_right < sidebar_w || tile_left > view_w) {
                                continue;
                            }
                            let key = TileKey {
                                doc_id: doc.doc_id,
                                page_index: p_idx,
                                scale_milli: crisp_scale_milli,
                                tile_col: col as u16,
                                tile_row: row as u16,
                                is_preview: false,
                            };
                            if let Some(bmp) = self.cache.get_touch(&key, frame) {
                                let dst = D2D_RECT_F {
                                    left: tile_left,
                                    top: tile_top,
                                    right: tile_right,
                                    bottom: tile_bot,
                                };
                                self.draw_page_bitmap(&bmp, dst, is_moving);
                            }
                        }
                    }
                }

                // Warm / Ivory paper reading tint
                if let Some(tint) = palette.warm_page_tint.or_else(|| {
                    if ui.page_paper == PagePaper::Ivory {
                        Some(Rgba::hex(0xF0DFBE, 0.16))
                    } else {
                        None
                    }
                }) {
                    self.set_color(tint);
                    self.ctx.FillRectangle(&draw_rect, &self.brush);
                }
            }

            if rot != 0 {
                self.ctx.SetTransform(&prev_rot_transform);
            }

            // Search match highlights for this page
            if search.open && !search.matches.is_empty() {
                for (m_idx, m) in search.matches.iter().enumerate() {
                    if m.page_index != p_idx {
                        continue;
                    }
                    let is_active = m_idx == search.active_index;
                    for nr in &m.rects {
                        let mr = D2D_RECT_F {
                            left: left + nr.left * pw - 1.5,
                            top: top + nr.top * ph - 1.0,
                            right: left + nr.right * pw + 1.5,
                            bottom: top + nr.bottom * ph + 1.0,
                        };
                        let rr = D2D1_ROUNDED_RECT {
                            rect: mr,
                            radiusX: 2.5,
                            radiusY: 2.5,
                        };
                        self.set_color(if is_active {
                            palette.search_active_fill
                        } else {
                            palette.search_match_fill
                        });
                        self.ctx.FillRoundedRectangle(&rr, &self.brush);
                        if is_active {
                            self.set_color(palette.search_active_border);
                            self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.4, None);
                        }
                    }
                }
            }

            // Interactive annotations overlay (Sticky Note vector pins & Highlight note badges)
            for annot in &doc.annotations {
                if annot.page_index != p_idx {
                    continue;
                }
                let action = UiAction::OpenAnnotPopover {
                    page_index: annot.page_index,
                    annot_index: annot.annot_index,
                };
                let is_open = p3.popover.as_ref().is_some_and(|p| {
                    p.page_index == annot.page_index && p.annot_index == annot.annot_index
                });
                let is_hovered = ui.hovered_action == Some(action);

                match annot.subtype {
                    AnnotSubtype::Highlight => {
                        if is_open || is_hovered {
                            // Merge horizontal word fragments on the same line and draw a clean
                            // subtle underline instead of boxing every single word.
                            let mut line_spans: Vec<(f32, f32, f32)> = Vec::new();
                            for nr in &annot.rects {
                                let l = left + nr.left * pw;
                                let r = left + nr.right * pw;
                                let b = top + nr.bottom * ph + 1.0;
                                if let Some(last) = line_spans
                                    .iter_mut()
                                    .find(|(_, _, lb)| (*lb - b).abs() < 4.5)
                                {
                                    last.0 = last.0.min(l);
                                    last.1 = last.1.max(r);
                                    last.2 = last.2.max(b);
                                } else {
                                    line_spans.push((l, r, b));
                                }
                            }
                            self.set_color(Rgba { a: 0.78, ..palette.accent });
                            for (sl, sr, sb) in line_spans {
                                self.ctx.DrawLine(
                                    D2D_POINT_2F { x: sl, y: sb },
                                    D2D_POINT_2F { x: sr, y: sb },
                                    &self.brush,
                                    1.6,
                                    None,
                                );
                            }
                        }
                        // Tiny vector note indicator badge perched on upper-right shoulder
                        // so it never overlaps the immediately following word on the same line
                        if !annot.contents.is_empty() {
                            let bx = (left + annot.bounds.right * pw - 6.0)
                                .clamp(page_rect.left + 2.0, page_rect.right - 14.0);
                            let by = (top + annot.bounds.top * ph - 10.0).max(page_rect.top + 2.0);
                            let badge = D2D_RECT_F {
                                left: bx,
                                top: by,
                                right: bx + 12.0,
                                bottom: by + 12.0,
                            };
                            ui.hit_targets.push(UiHitTarget { rect: badge, action });
                            self.draw_sticky_badge(
                                badge,
                                annot.color_rgb,
                                is_open || is_hovered,
                                palette,
                            );
                        }
                    }
                    AnnotSubtype::StickyNote => {
                        let cx = left + (annot.bounds.left + annot.bounds.right) * 0.5 * pw;
                        let cy = top + (annot.bounds.top + annot.bounds.bottom) * 0.5 * ph;
                        let side = (22.0 * zoom.clamp(0.85, 1.35)).clamp(20.0, 28.0);
                        let pin_r = D2D_RECT_F {
                            left: cx - side * 0.5,
                            top: cy - side * 0.5,
                            right: cx + side * 0.5,
                            bottom: cy + side * 0.5,
                        };
                        ui.hit_targets.push(UiHitTarget { rect: pin_r, action });
                        self.draw_sticky_badge(
                            pin_r,
                            annot.color_rgb,
                            is_open || is_hovered,
                            palette,
                        );
                    }
                }
            }

            // Text Selection overlay (Drawboard PDF style: continuous per-line strips + start/end circular handles)
            if let Some(sel) = p3.selection {
                if sel.page_index == p_idx && !sel.rects.is_empty() {
                    let is_dark = palette.canvas_bg.r < 0.3;
                    let outline_col = if is_dark {
                        Rgba::hex(0x94A3B8, 0.35)
                    } else {
                        Rgba::hex(0x475569, 0.32)
                    };
                    for nr in &sel.rects {
                        let sr = D2D_RECT_F {
                            left: left + nr.left * pw,
                            top: top + nr.top * ph - 0.5,
                            right: left + nr.right * pw,
                            bottom: top + nr.bottom * ph + 0.5,
                        };
                        self.set_color(palette.selection_fill);
                        self.ctx.FillRectangle(&sr, &self.brush);
                        self.set_color(outline_col);
                        self.ctx.DrawRectangle(&sr, &self.brush, 0.75, None);
                    }

                    // Start & End selection handles (crisp accent stem + hollow circle underneath)
                    let handle_core = palette.page_bg;
                    let draw_handle = |hx: f32, hy_top: f32, hy_bot: f32| {
                        self.set_color(palette.accent);
                        self.ctx.DrawLine(
                            D2D_POINT_2F { x: hx, y: hy_top },
                            D2D_POINT_2F { x: hx, y: hy_bot + 1.2 },
                            &self.brush,
                            1.6,
                            None,
                        );
                        let ell = D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: hx, y: hy_bot + 5.2 },
                            radiusX: 4.0,
                            radiusY: 4.0,
                        };
                        self.set_color(handle_core);
                        self.ctx.FillEllipse(&ell, &self.brush);
                        self.set_color(palette.accent);
                        self.ctx.DrawEllipse(&ell, &self.brush, 1.6, None);
                    };

                    if let Some(first) = sel.rects.first() {
                        draw_handle(
                            left + first.left * pw,
                            top + first.top * ph - 0.5,
                            top + first.bottom * ph + 0.5,
                        );
                    }
                    if let Some(last) = sel.rects.last() {
                        draw_handle(
                            left + last.right * pw,
                            top + last.top * ph - 0.5,
                            top + last.bottom * ph + 0.5,
                        );
                    }
                }
            }

            // Crisp 1px page edge
            self.set_color(palette.page_border);
            self.ctx.DrawRectangle(&page_rect, &self.brush, 1.0, None);
        }

        self.ctx.PopAxisAlignedClip();
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_epub_page(
        &mut self,
        doc_id: u64,
        epub: &crate::epub::EpubBook,
        page_index: usize,
        page_rect: D2D_RECT_F,
        zoom: f32,
        ivory_paper: bool,
    ) {
        use crate::epub::{
            BlockKind, EpubBlockContent, EPUB_CONTENT_W, EPUB_MARGIN_BOTTOM, EPUB_MARGIN_TOP,
            EPUB_MARGIN_X, EPUB_PAGE_H, EPUB_PAGE_W,
        };

        let (paper_bg, text_col, muted_col, rule_col) = if ivory_paper {
            (
                Rgba::hex(0xF6F0E1, 1.0),
                Rgba::hex(0x2A2218, 1.0),
                Rgba::hex(0x786A56, 1.0),
                Rgba::hex(0xDDD1B8, 1.0),
            )
        } else {
            (
                Rgba::hex(0xFFFFFF, 1.0),
                Rgba::hex(0x1A1D21, 1.0),
                Rgba::hex(0x6B7280, 1.0),
                Rgba::hex(0xD5DAE2, 1.0),
            )
        };

        self.set_color(paper_bg);
        self.ctx.FillRectangle(&page_rect, &self.brush);

        let Some(page) = epub.pages.get(page_index) else {
            return;
        };

        self.ctx
            .PushAxisAlignedClip(&page_rect, D2D1_ANTIALIAS_MODE_ALIASED);
        let mut prev_transform = Matrix3x2::default();
        self.ctx.GetTransform(&mut prev_transform);
        self.ctx.SetTransform(&Matrix3x2 {
            M11: zoom,
            M12: 0.0,
            M21: 0.0,
            M22: zoom,
            M31: page_rect.left,
            M32: page_rect.top,
        });

        // Subtle running chapter header & page number footer (skip on cover-only page 1)
        let is_cover_only = page_index == 0
            && page.blocks.len() == 1
            && matches!(page.blocks[0].content, EpubBlockContent::Image { .. });

        if !is_cover_only {
            if !page.chapter_title.is_empty() {
                let hdr_rect = D2D_RECT_F {
                    left: EPUB_MARGIN_X,
                    top: 18.0,
                    right: EPUB_PAGE_W - EPUB_MARGIN_X,
                    bottom: EPUB_MARGIN_TOP - 8.0,
                };
                self.draw_text(
                    &page.chapter_title,
                    hdr_rect,
                    &self.font_epub_meta,
                    muted_col,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                );
            }
            let footer_text = format!("{}", page.page_number);
            let ftr_rect = D2D_RECT_F {
                left: EPUB_MARGIN_X,
                top: EPUB_PAGE_H - EPUB_MARGIN_BOTTOM + 12.0,
                right: EPUB_PAGE_W - EPUB_MARGIN_X,
                bottom: EPUB_PAGE_H - 14.0,
            };
            self.draw_text(
                &footer_text,
                ftr_rect,
                &self.font_epub_meta,
                muted_col,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }

        for blk in &page.blocks {
            match &blk.content {
                EpubBlockContent::Rule => {
                    let y = blk.y_dips + blk.height_dips * 0.5;
                    self.set_color(rule_col);
                    self.ctx.DrawLine(
                        D2D_POINT_2F {
                            x: EPUB_MARGIN_X + EPUB_CONTENT_W * 0.25,
                            y,
                        },
                        D2D_POINT_2F {
                            x: EPUB_MARGIN_X + EPUB_CONTENT_W * 0.75,
                            y,
                        },
                        &self.brush,
                        1.0,
                        None,
                    );
                }
                EpubBlockContent::Image {
                    key,
                    width_dips,
                    height_dips,
                } => {
                    let cache_key = (doc_id, key.clone());
                    if !self.epub_bitmaps.contains_key(&cache_key) {
                        if let Some(img_data) = epub.images.get(key) {
                            let props = D2D1_BITMAP_PROPERTIES1 {
                                pixelFormat: D2D1_PIXEL_FORMAT {
                                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                                },
                                dpiX: 96.0,
                                dpiY: 96.0,
                                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                                ..Default::default()
                            };
                            if let Ok(bmp) = self.ctx.CreateBitmap(
                                D2D_SIZE_U {
                                    width: img_data.width,
                                    height: img_data.height,
                                },
                                Some(img_data.pbgra.as_ptr() as *const std::ffi::c_void),
                                img_data.width * 4,
                                &props,
                            ) {
                                self.epub_bitmaps.insert(cache_key.clone(), bmp);
                            }
                        }
                    }
                    if let Some(bmp) = self.epub_bitmaps.get(&cache_key) {
                        let x = EPUB_MARGIN_X + (EPUB_CONTENT_W - *width_dips).max(0.0) * 0.5;
                        let dst = D2D_RECT_F {
                            left: x,
                            top: blk.y_dips,
                            right: x + *width_dips,
                            bottom: blk.y_dips + *height_dips,
                        };
                        self.ctx.DrawBitmap(
                            bmp,
                            Some(&dst),
                            1.0,
                            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                            None,
                            None,
                        );
                    }
                }
                EpubBlockContent::Text {
                    text,
                    kind,
                    spans,
                    align_center,
                } => {
                    let indent = kind.left_indent();
                    let x = EPUB_MARGIN_X + indent;
                    let max_w = (EPUB_CONTENT_W - indent).max(60.0);
                    let max_h = (EPUB_PAGE_H - EPUB_MARGIN_BOTTOM - blk.y_dips + 24.0).max(24.0);

                    if *kind == BlockKind::Quote {
                        self.set_color(rule_col);
                        self.ctx.FillRectangle(
                            &D2D_RECT_F {
                                left: EPUB_MARGIN_X + 6.0,
                                top: blk.y_dips + 2.0,
                                right: EPUB_MARGIN_X + 9.0,
                                bottom: blk.y_dips + blk.height_dips.max(16.0) - 2.0,
                            },
                            &self.brush,
                        );
                    }

                    let fmt = match kind {
                        BlockKind::Heading1 => &self.font_epub_h1,
                        BlockKind::Heading2 => &self.font_epub_h2,
                        BlockKind::Heading3 => &self.font_epub_h3,
                        BlockKind::Quote => &self.font_epub_quote,
                        BlockKind::Body | BlockKind::ListItem => &self.font_epub_body,
                    };
                    let wide: Vec<u16> = text.encode_utf16().collect();
                    if let Ok(layout) = self.dwrite.CreateTextLayout(&wide, fmt, max_w, max_h) {
                        if *align_center {
                            let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                        }
                        if *kind == BlockKind::Quote {
                            let _ = layout.SetFontStyle(
                                DWRITE_FONT_STYLE_ITALIC,
                                DWRITE_TEXT_RANGE {
                                    startPosition: 0,
                                    length: wide.len() as u32,
                                },
                            );
                        }
                        for sp in spans {
                            let range = DWRITE_TEXT_RANGE {
                                startPosition: sp.start_u16,
                                length: sp.len_u16,
                            };
                            if sp.bold {
                                let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range);
                            }
                            if sp.italic {
                                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range);
                            }
                        }
                        let color = if *kind == BlockKind::Quote {
                            muted_col
                        } else {
                            text_col
                        };
                        self.set_color(color);
                        self.ctx.DrawTextLayout(
                            D2D_POINT_2F { x, y: blk.y_dips },
                            &layout,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                }
            }
        }

        self.ctx.SetTransform(&prev_transform);
        self.ctx.PopAxisAlignedClip();
    }

    unsafe fn draw_page_bitmap(
        &self,
        bmp: &ID2D1Bitmap1,
        dst: D2D_RECT_F,
        is_moving: bool,
    ) {
        let sz = bmp.GetPixelSize();
        let dst_w_px = ((dst.right - dst.left) * self.dpi_scale).max(1.0);
        let dst_h_px = ((dst.bottom - dst.top) * self.dpi_scale).max(1.0);
        let scale_err = ((sz.width as f32 / dst_w_px) - 1.0)
            .abs()
            .max(((sz.height as f32 / dst_h_px) - 1.0).abs());
        // Use fast hardware bilinear while actively moving or at exact 1:1 texel match;
        // use high-quality cubic downsampling when stationary so text stays razor sharp.
        let mode = if is_moving || scale_err < 0.015 {
            D2D1_INTERPOLATION_MODE_LINEAR
        } else {
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
        };

        self.ctx.DrawBitmap(bmp, Some(&dst), 1.0, mode, None, None);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_top_bar(
        &self,
        doc: Option<&DocumentMeta>,
        tabs: &[TabLabel<'_>],
        search_open: bool,
        p3: &Phase3UiView<'_>,
        _scroll: &ScrollEngine,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        view_w: f32,
        top_h: f32,
    ) {
        self.set_color(palette.bar_bg);
        self.ctx.FillRectangle(
            &D2D_RECT_F { left: 0.0, top: 0.0, right: view_w, bottom: top_h },
            &self.brush,
        );
        // Bottom hairline drawn FIRST so the Drawboard-style curved active tab seamlessly overrides it
        self.set_color(palette.bar_border);
        self.ctx.DrawLine(
            D2D_POINT_2F { x: 0.0, y: top_h - 0.5 },
            D2D_POINT_2F { x: view_w, y: top_h - 0.5 },
            &self.brush,
            1.0,
            None,
        );

        let btn_y0 = 3.0;
        let btn_y1 = top_h - 3.0;

        // Left: Crisp 16x16 brand mark (like Drawboard / SumatraPDF) + Outline/Notes toggle (F12)
        let mut lx = 7.0;
        if let Some(ref bmp) = self.brand_bitmap {
            let icon_sz = 16.0;
            let iy = (top_h - icon_sz) * 0.5;
            let brand_r = D2D_RECT_F {
                left: lx,
                top: iy,
                right: lx + icon_sz,
                bottom: iy + icon_sz,
            };
            self.ctx.DrawBitmap(
                bmp,
                Some(&brand_r),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
            lx += icon_sz + 5.0;
        }
        let out_rect = D2D_RECT_F { left: lx, top: btn_y0, right: lx + 22.0, bottom: btn_y1 };
        self.draw_icon_button(out_rect, UiAction::ToggleOutline, ui, palette, ui.outline_open);
        self.draw_sidebar_icon(
            out_rect,
            if ui.outline_open { palette.accent } else { palette.icon_default },
        );
        lx += 24.0;

        let home_active = p3.home_open || doc.is_none();
        let home_rect = D2D_RECT_F { left: lx, top: btn_y0, right: lx + 22.0, bottom: btn_y1 };
        self.draw_icon_button(home_rect, UiAction::GoHome, ui, palette, home_active);
        self.draw_home_icon(
            home_rect,
            if home_active { palette.accent } else { palette.icon_default },
        );
        lx += 26.0;

        // Reserve right side: Caption controls (104px) + divider (10px) + compact tools
        let mut right_used = 104.0 + 10.0 + 26.0; // caption + divider + tuning
        right_used += 78.0; // Theme picker pill (icon + label + chevron)
        if doc.is_some() {
            right_used += 26.0 + 26.0 + 26.0 + 26.0 + 4.0; // Search + Sticky Note + Save + Print
        }
        // Leave >=44px empty draggable HTCAPTION area between `+` button and right controls
        let tabs_max_x = (view_w - right_used - 72.0).max(lx + 40.0);

        if tabs.is_empty() {
            let open_rect = D2D_RECT_F { left: lx, top: btn_y0, right: lx + 22.0, bottom: btn_y1 };
            self.draw_icon_button(open_rect, UiAction::OpenFile, ui, palette, false);
            self.draw_folder_icon(open_rect, palette.icon_default);
            lx += 28.0;
            self.draw_text(
                "AtomPDF",
                D2D_RECT_F { left: lx, top: 0.0, right: tabs_max_x, bottom: top_h },
                &self.font_tab_bold,
                palette.text_primary,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        } else {
            let avail = (tabs_max_x - lx).max(60.0);
            let gap = 2.0;
            let count = tabs.len() as f32;
            let min_tab_w = 56.0f32;
            let tab_w = ((avail - gap * (count - 1.0)) / count).clamp(min_tab_w, 200.0);
            let max_visible = ((avail + gap) / (min_tab_w + gap)).floor().max(1.0) as usize;
            let active_idx = tabs.iter().position(|t| t.active).unwrap_or(0);
            let start_idx = if tabs.len() > max_visible && active_idx >= max_visible {
                (active_idx + 1 - max_visible).min(tabs.len() - max_visible)
            } else {
                0
            };

            for (idx, tab) in tabs.iter().enumerate().skip(start_idx) {
                if lx + 40.0 > tabs_max_x {
                    break;
                }
                let tw = tab_w.min(tabs_max_x - lx);
                let tr = D2D_RECT_F {
                    left: lx,
                    top: 3.0,
                    right: lx + tw,
                    bottom: top_h,
                };
                let sel_action = UiAction::SelectTab(idx);
                let close_action = UiAction::CloseTab(idx);
                let is_hovered = ui.hovered_action == Some(sel_action)
                    || ui.hovered_action == Some(close_action);

                ui.hit_targets.push(UiHitTarget { rect: tr, action: sel_action });

                if tab.active {
                    self.draw_curved_active_tab(tr, palette);
                } else {
                    if is_hovered {
                        self.set_color(palette.tab_hover_bg);
                        self.ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: tr.left + 2.0,
                                    top: tr.top + 1.0,
                                    right: tr.right - 2.0,
                                    bottom: tr.bottom - 3.0,
                                },
                                radiusX: 5.5,
                                radiusY: 5.5,
                            },
                            &self.brush,
                        );
                    }
                    // Subtle vertical separator between adjacent inactive tabs
                    let next_active = tabs.get(idx + 1).is_some_and(|n| n.active);
                    let next_hovered = ui.hovered_action == Some(UiAction::SelectTab(idx + 1))
                        || ui.hovered_action == Some(UiAction::CloseTab(idx + 1));
                    if idx + 1 < tabs.len() && !is_hovered && !next_active && !next_hovered {
                        self.set_color(palette.bar_border);
                        self.ctx.DrawLine(
                            D2D_POINT_2F { x: tr.right + 1.0, y: 8.0 },
                            D2D_POINT_2F { x: tr.right + 1.0, y: top_h - 8.0 },
                            &self.brush,
                            1.0,
                            None,
                        );
                    }
                }

                // Left micro indicator inside tab: amber dirty dot when modified, else sleek vector doc glyph
                let icon_cx = tr.left + 12.0;
                let icon_cy = (tr.top + tr.bottom) * 0.5;
                if tab.dirty {
                    self.set_color(palette.dirty_dot);
                    self.ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: icon_cx, y: icon_cy },
                            radiusX: 3.1,
                            radiusY: 3.1,
                        },
                        &self.brush,
                    );
                } else {
                    self.draw_tab_doc_icon(
                        icon_cx,
                        icon_cy,
                        if tab.active { palette.text_secondary } else { palette.text_muted },
                    );
                }

                // Close `x` button on active or hovered tab
                let show_close = tab.active || is_hovered;
                let text_right = if show_close { tr.right - 22.0 } else { tr.right - 8.0 };
                self.draw_text(
                    tab.title,
                    D2D_RECT_F {
                        left: tr.left + 21.0,
                        top: tr.top,
                        right: text_right.max(tr.left + 26.0),
                        bottom: tr.bottom - 1.0,
                    },
                    if tab.active { &self.font_tab_bold } else { &self.font_tab },
                    if tab.active { palette.text_primary } else { palette.text_secondary },
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );

                if show_close {
                    let cr = D2D_RECT_F {
                        left: tr.right - 20.0,
                        top: tr.top + 4.5,
                        right: tr.right - 5.0,
                        bottom: tr.bottom - 5.5,
                    };
                    ui.hit_targets.push(UiHitTarget { rect: cr, action: close_action });
                    if ui.hovered_action == Some(close_action) {
                        self.set_color(palette.icon_hover_bg);
                        self.ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: (cr.left + cr.right) * 0.5,
                                    y: (cr.top + cr.bottom) * 0.5,
                                },
                                radiusX: 7.5,
                                radiusY: 7.5,
                            },
                            &self.brush,
                        );
                    }
                    self.draw_close_icon(cr, palette.text_secondary, 2.7);
                }

                lx += tw + gap;
            }

            // Drawboard-inspired compact circular `+` button right beside tabs
            let add_cx = lx + 14.0;
            let add_cy = top_h * 0.5 + 0.5;
            let add_rect = D2D_RECT_F {
                left: add_cx - 9.5,
                top: add_cy - 9.5,
                right: add_cx + 9.5,
                bottom: add_cy + 9.5,
            };
            ui.hit_targets.push(UiHitTarget { rect: add_rect, action: UiAction::OpenFile });
            let add_hovered = ui.hovered_action == Some(UiAction::OpenFile);
            self.set_color(if add_hovered {
                palette.icon_hover_bg
            } else {
                palette.tab_add_bg
            });
            self.ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: add_cx, y: add_cy },
                    radiusX: 9.0,
                    radiusY: 9.0,
                },
                &self.brush,
            );
            self.draw_plus_icon_sized(add_rect, palette.icon_default, 3.6);
        }

        // Far-right integrated Window Caption Controls (— / □ / ×), Sumatra/Drawboard single-row density
        let mut rx = view_w;

        let close_w = 36.0;
        let close_r = D2D_RECT_F { left: rx - close_w, top: 0.0, right: rx, bottom: top_h };
        ui.hit_targets.push(UiHitTarget { rect: close_r, action: UiAction::WinClose });
        let close_hov = ui.hovered_action == Some(UiAction::WinClose);
        if close_hov {
            self.set_color(palette.close_hover_bg);
            self.ctx.FillRectangle(&close_r, &self.brush);
        }
        self.draw_close_icon(
            close_r,
            if close_hov { Rgba::hex(0xFFFFFF, 1.0) } else { palette.icon_default },
            3.8,
        );
        rx -= close_w;

        let max_w = 34.0;
        let max_r = D2D_RECT_F { left: rx - max_w, top: 0.0, right: rx, bottom: top_h };
        ui.hit_targets.push(UiHitTarget { rect: max_r, action: UiAction::WinMaximize });
        if ui.hovered_action == Some(UiAction::WinMaximize) {
            self.set_color(palette.icon_hover_bg);
            self.ctx.FillRectangle(&max_r, &self.brush);
        }
        self.draw_win_max_icon(max_r, palette.icon_default, p3.window_maximized);
        rx -= max_w;

        let min_w = 34.0;
        let min_r = D2D_RECT_F { left: rx - min_w, top: 0.0, right: rx, bottom: top_h };
        ui.hit_targets.push(UiHitTarget { rect: min_r, action: UiAction::WinMinimize });
        if ui.hovered_action == Some(UiAction::WinMinimize) {
            self.set_color(palette.icon_hover_bg);
            self.ctx.FillRectangle(&min_r, &self.brush);
        }
        self.draw_win_min_icon(min_r, palette.icon_default);
        rx -= min_w;

        // Subtle divider separating window chrome from reader tools
        self.set_color(palette.bar_border);
        self.ctx.DrawLine(
            D2D_POINT_2F { x: rx - 4.0, y: 7.0 },
            D2D_POINT_2F { x: rx - 4.0, y: top_h - 7.0 },
            &self.brush,
            1.0,
            None,
        );
        rx -= 10.0;

        // Compact reader tools (22 DIP tall inside 28 DIP bar)
        let tune_rect = D2D_RECT_F { left: rx - 24.0, top: btn_y0, right: rx, bottom: btn_y1 };
        self.draw_icon_button(tune_rect, UiAction::ToggleTuningPanel, ui, palette, ui.tuning_open);
        self.draw_sliders_icon(
            tune_rect,
            if ui.tuning_open { palette.accent } else { palette.icon_default },
        );
        rx -= 26.0;

        // Sumatra-inspired Theme Picker trigger (contrast icon + label + dropdown chevron)
        let theme_w = 74.0;
        let theme_rect = D2D_RECT_F { left: rx - theme_w, top: btn_y0, right: rx, bottom: btn_y1 };
        self.draw_icon_button(theme_rect, UiAction::ToggleThemeMenu, ui, palette, ui.theme_menu_open);
        let theme_icon_col = if ui.theme_menu_open {
            palette.accent
        } else {
            palette.icon_default
        };
        let theme_text_col = if ui.theme_menu_open {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        self.draw_contrast_icon(
            theme_rect.left + 11.5,
            (theme_rect.top + theme_rect.bottom) * 0.5,
            5.0,
            theme_icon_col,
        );
        self.draw_text(
            ui.theme_mode.label(),
            D2D_RECT_F {
                left: theme_rect.left + 19.0,
                top: theme_rect.top,
                right: theme_rect.right - 15.0,
                bottom: theme_rect.bottom,
            },
            &self.font_small,
            theme_text_col,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        self.draw_chevron_down(
            theme_rect.right - 9.0,
            (theme_rect.top + theme_rect.bottom) * 0.5 + 0.5,
            theme_text_col,
        );
        rx -= theme_w + 4.0;

        if doc.is_some() {
            // Search toggle button (Ctrl+F)
            let sch_rect = D2D_RECT_F { left: rx - 24.0, top: btn_y0, right: rx, bottom: btn_y1 };
            self.draw_icon_button(sch_rect, UiAction::ToggleSearch, ui, palette, search_open);
            self.draw_search_icon(
                sch_rect,
                if search_open { palette.accent } else { palette.icon_default },
            );
            rx -= 26.0;

            // Sticky Note placement mode toggle (N)
            let note_rect = D2D_RECT_F { left: rx - 24.0, top: btn_y0, right: rx, bottom: btn_y1 };
            self.draw_icon_button(note_rect, UiAction::ToggleNotePlaceMode, ui, palette, ui.note_place_mode);
            self.draw_note_pin_icon(
                note_rect,
                if ui.note_place_mode { palette.accent } else { palette.icon_default },
            );
            rx -= 26.0;

            // Atomic Direct Save button (Ctrl+S)
            let save_rect = D2D_RECT_F { left: rx - 24.0, top: btn_y0, right: rx, bottom: btn_y1 };
            self.draw_icon_button(save_rect, UiAction::SaveDocument, ui, palette, false);
            self.draw_save_icon(
                save_rect,
                if p3.active_tab_dirty { palette.accent } else { palette.icon_default },
            );
            if p3.active_tab_dirty {
                self.set_color(palette.dirty_dot);
                self.ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: save_rect.right - 4.5, y: save_rect.top + 4.5 },
                        radiusX: 2.3,
                        radiusY: 2.3,
                    },
                    &self.brush,
                );
            }
            rx -= 26.0;

            // Native Print button (Ctrl+P)
            let print_rect = D2D_RECT_F { left: rx - 24.0, top: btn_y0, right: rx, bottom: btn_y1 };
            self.draw_icon_button(print_rect, UiAction::PrintDocument, ui, palette, false);
            self.draw_print_icon(print_rect, palette.icon_default);
        }
    }

    unsafe fn draw_curved_active_tab(&self, tr: D2D_RECT_F, palette: &ThemePalette) {
        let l = tr.left;
        let r = tr.right;
        let top = tr.top;
        let bot = tr.bottom;
        let rt = 6.5f32.min((r - l) * 0.25);
        let rb = 5.5f32;

        // Filled closed Drawboard-style curved tab with flared bottom fillets
        if let Ok(geo) = self.d2d_factory.CreatePathGeometry() {
            if let Ok(sink) = geo.Open() {
                sink.BeginFigure(D2D_POINT_2F { x: l - rb, y: bot }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: l, y: bot - rb },
                    size: D2D_SIZE_F { width: rb, height: rb },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F { x: l, y: top + rt });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: l + rt, y: top },
                    size: D2D_SIZE_F { width: rt, height: rt },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F { x: r - rt, y: top });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: r, y: top + rt },
                    size: D2D_SIZE_F { width: rt, height: rt },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F { x: r, y: bot - rb });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: r + rb, y: bot },
                    size: D2D_SIZE_F { width: rb, height: rb },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                let _ = sink.Close();
                self.set_color(palette.tab_active_bg);
                self.ctx.FillGeometry(&geo, &self.brush, None);
            }
        }

        // Open top/side rim stroke (leaves bottom edge seamlessly open!)
        if let Ok(rim) = self.d2d_factory.CreatePathGeometry() {
            if let Ok(sink) = rim.Open() {
                sink.BeginFigure(D2D_POINT_2F { x: l - rb, y: bot - 0.5 }, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: l, y: bot - rb },
                    size: D2D_SIZE_F { width: rb, height: rb },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F { x: l, y: top + rt });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: l + rt, y: top + 0.5 },
                    size: D2D_SIZE_F { width: rt, height: rt },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F { x: r - rt, y: top + 0.5 });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: r, y: top + rt },
                    size: D2D_SIZE_F { width: rt, height: rt },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F { x: r, y: bot - rb });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: r + rb, y: bot - 0.5 },
                    size: D2D_SIZE_F { width: rb, height: rb },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
                self.set_color(palette.bar_border);
                self.ctx.DrawGeometry(&rim, &self.brush, 0.9, None);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_outline_sidebar(
        &self,
        doc: Option<&DocumentMeta>,
        scroll: &ScrollEngine,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        sidebar_w: f32,
        view_h: f32,
        top_h: f32,
    ) {
        let panel_rect = D2D_RECT_F {
            left: 0.0,
            top: top_h,
            right: sidebar_w,
            bottom: view_h,
        };
        ui.sidebar_rect = Some(panel_rect);

        self.ctx.PushAxisAlignedClip(&panel_rect, D2D1_ANTIALIAS_MODE_ALIASED);

        // Second neutral surface layer (per Impeccable Operate mode guidance)
        self.set_color(palette.sidebar_bg);
        self.ctx.FillRectangle(&panel_rect, &self.brush);

        // Slide content gently with sidebar width so text doesn't squish while animating
        let x_off = sidebar_w - SIDEBAR_WIDTH;
        let header_h = 38.0;

        // Clean segmented header switcher: Contents | Notes
        let seg_bg = D2D_RECT_F {
            left: x_off + 10.0,
            top: top_h + 6.0,
            right: x_off + SIDEBAR_WIDTH - 10.0,
            bottom: top_h + header_h - 6.0,
        };
        self.set_color(palette.input_bg);
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: seg_bg, radiusX: 6.0, radiusY: 6.0 },
            &self.brush,
        );
        let seg_mid = (seg_bg.left + seg_bg.right) * 0.5;
        let tab_contents_r = D2D_RECT_F {
            left: seg_bg.left + 2.0,
            top: seg_bg.top + 2.0,
            right: seg_mid - 1.0,
            bottom: seg_bg.bottom - 2.0,
        };
        let tab_notes_r = D2D_RECT_F {
            left: seg_mid + 1.0,
            top: seg_bg.top + 2.0,
            right: seg_bg.right - 2.0,
            bottom: seg_bg.bottom - 2.0,
        };
        ui.hit_targets.push(UiHitTarget {
            rect: tab_contents_r,
            action: UiAction::SelectSidebarTab(SidebarTab::Contents),
        });
        ui.hit_targets.push(UiHitTarget {
            rect: tab_notes_r,
            action: UiAction::SelectSidebarTab(SidebarTab::Notes),
        });

        let active_seg = match ui.sidebar_tab {
            SidebarTab::Contents => tab_contents_r,
            SidebarTab::Notes => tab_notes_r,
        };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: active_seg, radiusX: 4.5, radiusY: 4.5 },
            &self.brush,
        );
        self.set_color(palette.bar_border);
        self.ctx.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: active_seg, radiusX: 4.5, radiusY: 4.5 },
            &self.brush,
            0.8,
            None,
        );

        let contents_label = if doc.is_some_and(|d| !d.outline.is_empty()) {
            "Contents"
        } else {
            "Pages"
        };
        self.draw_text(
            contents_label,
            tab_contents_r,
            if ui.sidebar_tab == SidebarTab::Contents { &self.font_tab_bold } else { &self.font_tab },
            if ui.sidebar_tab == SidebarTab::Contents { palette.text_primary } else { palette.text_secondary },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        let annot_count = doc.map_or(0, |d| d.annotations.len());
        let notes_label = if annot_count > 0 {
            format!("Notes ({annot_count})")
        } else {
            "Notes".to_string()
        };
        self.draw_text(
            &notes_label,
            tab_notes_r,
            if ui.sidebar_tab == SidebarTab::Notes { &self.font_tab_bold } else { &self.font_tab },
            if ui.sidebar_tab == SidebarTab::Notes { palette.text_primary } else { palette.text_secondary },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );

        self.set_color(palette.bar_border);
        self.ctx.DrawLine(
            D2D_POINT_2F { x: x_off + 10.0, y: top_h + header_h },
            D2D_POINT_2F { x: x_off + SIDEBAR_WIDTH - 10.0, y: top_h + header_h },
            &self.brush,
            1.0,
            None,
        );

        let list_top = top_h + header_h + 6.0;
        let list_h = (view_h - list_top - 8.0).max(1.0);
        self.ctx.PushAxisAlignedClip(
            &D2D_RECT_F { left: 0.0, top: list_top, right: sidebar_w, bottom: view_h },
            D2D1_ANTIALIAS_MODE_ALIASED,
        );

        if let Some(doc) = doc {
            if ui.sidebar_tab == SidebarTab::Notes {
                if doc.annotations.is_empty() {
                    ui.sidebar_max_scroll_y = 0.0;
                    ui.sidebar_scroll_y = 0.0;
                    self.draw_text(
                        "No highlights or notes yet",
                        D2D_RECT_F {
                            left: x_off + 16.0,
                            top: list_top + 18.0,
                            right: x_off + SIDEBAR_WIDTH - 16.0,
                            bottom: list_top + 38.0,
                        },
                        &self.font_ui_bold,
                        palette.text_secondary,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                    self.draw_text(
                        "Drag over text to highlight (H) or press N to pin a sticky note.",
                        D2D_RECT_F {
                            left: x_off + 16.0,
                            top: list_top + 42.0,
                            right: x_off + SIDEBAR_WIDTH - 16.0,
                            bottom: list_top + 96.0,
                        },
                        &self.font_note,
                        palette.text_muted,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                } else {
                    let row_h = 46.0;
                    let total_h = doc.annotations.len() as f32 * row_h + 12.0;
                    ui.sidebar_max_scroll_y = (total_h - list_h).max(0.0);
                    ui.sidebar_scroll_y = ui.sidebar_scroll_y.clamp(0.0, ui.sidebar_max_scroll_y);

                    for (i, annot) in doc.annotations.iter().enumerate() {
                        let ry = list_top + i as f32 * row_h - ui.sidebar_scroll_y;
                        if ry + row_h < list_top || ry > view_h {
                            continue;
                        }
                        let rr_rect = D2D_RECT_F {
                            left: x_off + 8.0,
                            top: ry + 2.0,
                            right: x_off + SIDEBAR_WIDTH - 8.0,
                            bottom: ry + row_h - 2.0,
                        };
                        let action = UiAction::AnnotJump {
                            page_index: annot.page_index,
                            annot_index: annot.annot_index,
                        };
                        ui.hit_targets.push(UiHitTarget { rect: rr_rect, action });

                        if ui.hovered_action == Some(action) {
                            self.set_color(palette.icon_hover_bg);
                            self.ctx.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: rr_rect, radiusX: 6.0, radiusY: 6.0 },
                                &self.brush,
                            );
                        }

                        // Color swatch dot or mini sticky pin on left
                        let sw_cx = rr_rect.left + 14.0;
                        let sw_cy = rr_rect.top + 14.0;
                        let sw_c = Rgba::hex(annot.color_rgb, 1.0);
                        match annot.subtype {
                            AnnotSubtype::Highlight => {
                                self.set_color(sw_c);
                                self.ctx.FillEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F { x: sw_cx, y: sw_cy },
                                        radiusX: 5.0,
                                        radiusY: 5.0,
                                    },
                                    &self.brush,
                                );
                                self.set_color(Rgba::hex(0x0F172A, 0.22));
                                self.ctx.DrawEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F { x: sw_cx, y: sw_cy },
                                        radiusX: 5.0,
                                        radiusY: 5.0,
                                    },
                                    &self.brush,
                                    0.9,
                                    None,
                                );
                            }
                            AnnotSubtype::StickyNote => {
                                let mr = D2D_RECT_F {
                                    left: sw_cx - 5.5,
                                    top: sw_cy - 5.5,
                                    right: sw_cx + 5.5,
                                    bottom: sw_cy + 5.5,
                                };
                                self.set_color(sw_c);
                                self.ctx.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT { rect: mr, radiusX: 2.0, radiusY: 2.0 },
                                    &self.brush,
                                );
                                self.set_color(Rgba::hex(0x0F172A, 0.30));
                                self.ctx.DrawRoundedRectangle(
                                    &D2D1_ROUNDED_RECT { rect: mr, radiusX: 2.0, radiusY: 2.0 },
                                    &self.brush,
                                    0.9,
                                    None,
                                );
                            }
                        }

                        let first_line = annot
                            .contents
                            .lines()
                            .map(str::trim)
                            .find(|l| !l.is_empty());
                        let title = first_line.unwrap_or(match annot.subtype {
                            AnnotSubtype::Highlight => "Highlight",
                            AnnotSubtype::StickyNote => "Sticky Note",
                        });
                        let subtitle = match annot.subtype {
                            AnnotSubtype::Highlight => format!("Highlight  •  Page {}", annot.page_index + 1),
                            AnnotSubtype::StickyNote => format!("Sticky Note  •  Page {}", annot.page_index + 1),
                        };

                        self.draw_text(
                            title,
                            D2D_RECT_F {
                                left: rr_rect.left + 26.0,
                                top: rr_rect.top + 3.0,
                                right: rr_rect.right - 8.0,
                                bottom: rr_rect.top + 22.0,
                            },
                            &self.font_ui_bold,
                            palette.text_primary,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        );
                        self.draw_text(
                            &subtitle,
                            D2D_RECT_F {
                                left: rr_rect.left + 26.0,
                                top: rr_rect.top + 21.0,
                                right: rr_rect.right - 8.0,
                                bottom: rr_rect.bottom - 2.0,
                            },
                            &self.font_small,
                            palette.text_muted,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                        );

                        // Subtle thin row separator
                        if i + 1 < doc.annotations.len() {
                            self.set_color(Rgba {
                                a: palette.bar_border.a * 0.55,
                                ..palette.bar_border
                            });
                            self.ctx.DrawLine(
                                D2D_POINT_2F { x: rr_rect.left + 26.0, y: ry + row_h },
                                D2D_POINT_2F { x: rr_rect.right - 6.0, y: ry + row_h },
                                &self.brush,
                                0.8,
                                None,
                            );
                        }
                    }
                }
            } else {
            let canvas_h = (view_h - top_h).max(1.0);
            let center_unscaled =
                ((scroll.y as f32) + canvas_h * 0.5) / (scroll.zoom as f32).max(0.05);
            let current_page = doc.current_page_at(center_unscaled);
            let row_h = 30.0;

            if !doc.outline.is_empty() {
                let total_h = doc.outline.len() as f32 * row_h + 12.0;
                ui.sidebar_max_scroll_y = (total_h - list_h).max(0.0);
                ui.sidebar_scroll_y = ui.sidebar_scroll_y.clamp(0.0, ui.sidebar_max_scroll_y);

                // Find active outline entry (last entry with page_index <= current_page)
                let active_idx = doc
                    .outline
                    .iter()
                    .rposition(|it| it.page_index <= current_page);

                for (i, item) in doc.outline.iter().enumerate() {
                    let ry = list_top + i as f32 * row_h - ui.sidebar_scroll_y;
                    if ry + row_h < list_top || ry > view_h {
                        continue;
                    }
                    let rr_rect = D2D_RECT_F {
                        left: x_off + 8.0,
                        top: ry + 1.0,
                        right: x_off + SIDEBAR_WIDTH - 8.0,
                        bottom: ry + row_h - 1.0,
                    };
                    let y_milli = item.y_frac.map(|f| (f * 1000.0).round() as i32).unwrap_or(-1);
                    let action = UiAction::OutlineJump {
                        page_index: item.page_index,
                        y_milli,
                    };
                    ui.hit_targets.push(UiHitTarget { rect: rr_rect, action });

                    let is_active = active_idx == Some(i);
                    let is_hovered = ui.hovered_action == Some(action);
                    if is_active {
                        self.set_color(palette.accent_soft);
                        self.ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: rr_rect, radiusX: 6.0, radiusY: 6.0 },
                            &self.brush,
                        );
                    } else if is_hovered {
                        self.set_color(palette.icon_hover_bg);
                        self.ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: rr_rect, radiusX: 6.0, radiusY: 6.0 },
                            &self.brush,
                        );
                    }

                    let indent = (item.depth as f32 * 13.0).min(64.0);
                    self.draw_text(
                        &item.title,
                        D2D_RECT_F {
                            left: rr_rect.left + 10.0 + indent,
                            top: rr_rect.top,
                            right: rr_rect.right - 38.0,
                            bottom: rr_rect.bottom,
                        },
                        if is_active { &self.font_ui_bold } else { &self.font_ui },
                        if is_active { palette.accent } else { palette.text_primary },
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                    let p_str = format!("{}", item.page_index + 1);
                    self.draw_text(
                        &p_str,
                        D2D_RECT_F {
                            left: rr_rect.right - 36.0,
                            top: rr_rect.top,
                            right: rr_rect.right - 8.0,
                            bottom: rr_rect.bottom,
                        },
                        &self.font_small,
                        palette.text_muted,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                    );
                }
            } else {
                // Fallback: clean fast page navigator list when PDF has no embedded outline
                let total_h = doc.pages.len() as f32 * row_h + 12.0;
                ui.sidebar_max_scroll_y = (total_h - list_h).max(0.0);
                ui.sidebar_scroll_y = ui.sidebar_scroll_y.clamp(0.0, ui.sidebar_max_scroll_y);

                let first_vis = (ui.sidebar_scroll_y / row_h).floor().max(0.0) as usize;
                let last_vis = (((ui.sidebar_scroll_y + list_h) / row_h).ceil() as usize + 1)
                    .min(doc.pages.len());

                for p_idx in first_vis..last_vis {
                    let ry = list_top + p_idx as f32 * row_h - ui.sidebar_scroll_y;
                    let rr_rect = D2D_RECT_F {
                        left: x_off + 8.0,
                        top: ry + 1.0,
                        right: x_off + SIDEBAR_WIDTH - 8.0,
                        bottom: ry + row_h - 1.0,
                    };
                    let action = UiAction::OutlineJump {
                        page_index: p_idx,
                        y_milli: -1,
                    };
                    ui.hit_targets.push(UiHitTarget { rect: rr_rect, action });

                    let is_active = p_idx == current_page;
                    let is_hovered = ui.hovered_action == Some(action);
                    if is_active {
                        self.set_color(palette.accent_soft);
                        self.ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: rr_rect, radiusX: 6.0, radiusY: 6.0 },
                            &self.brush,
                        );
                    } else if is_hovered {
                        self.set_color(palette.icon_hover_bg);
                        self.ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: rr_rect, radiusX: 6.0, radiusY: 6.0 },
                            &self.brush,
                        );
                    }
                    let label = format!("Page {}", p_idx + 1);
                    self.draw_text(
                        &label,
                        D2D_RECT_F {
                            left: rr_rect.left + 12.0,
                            top: rr_rect.top,
                            right: rr_rect.right - 12.0,
                            bottom: rr_rect.bottom,
                        },
                        if is_active { &self.font_ui_bold } else { &self.font_ui },
                        if is_active { palette.accent } else { palette.text_primary },
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                    );
                }
            }
            }
        } else {
            self.draw_text(
                "Open a PDF to browse contents",
                D2D_RECT_F {
                    left: x_off + 16.0,
                    top: list_top + 12.0,
                    right: x_off + SIDEBAR_WIDTH - 16.0,
                    bottom: list_top + 44.0,
                },
                &self.font_small,
                palette.text_muted,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }

        self.ctx.PopAxisAlignedClip();

        // Crisp 1px right divider
        self.set_color(palette.bar_border);
        self.ctx.DrawLine(
            D2D_POINT_2F { x: sidebar_w - 0.5, y: top_h },
            D2D_POINT_2F { x: sidebar_w - 0.5, y: view_h },
            &self.brush,
            1.0,
            None,
        );

        self.ctx.PopAxisAlignedClip();
    }

    unsafe fn draw_search_bar(
        &self,
        search: &SearchUiView<'_>,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        view_w: f32,
        top_h: f32,
    ) {
        let bar_w = 344.0f32.min(view_w - 28.0);
        let bar_h = 40.0;
        let left = (view_w - bar_w - 18.0).max(12.0);
        let top = top_h + 10.0;
        let rect = D2D_RECT_F {
            left,
            top,
            right: left + bar_w,
            bottom: top + bar_h,
        };

        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 10.0,
            radiusY: 10.0,
        };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        // Active visible focus ring per Impeccable craft floor
        self.set_color(palette.accent);
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.5, None);

        // Input hit zone
        let input_right = rect.right - 134.0;
        let input_rect = D2D_RECT_F {
            left: rect.left + 8.0,
            top: rect.top + 5.0,
            right: input_right.max(rect.left + 80.0),
            bottom: rect.bottom - 5.0,
        };
        ui.hit_targets.push(UiHitTarget {
            rect: input_rect,
            action: UiAction::SearchInputFocus,
        });
        self.set_color(palette.input_bg);
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: input_rect, radiusX: 6.0, radiusY: 6.0 },
            &self.brush,
        );

        let text_box = D2D_RECT_F {
            left: input_rect.left + 10.0,
            top: input_rect.top,
            right: input_rect.right - 8.0,
            bottom: input_rect.bottom,
        };
        if search.query.is_empty() {
            self.draw_text(
                "Find in document...",
                text_box,
                &self.font_ui,
                palette.text_muted,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        } else {
            let shown = if search.caret_visible {
                format!("{}|", search.query)
            } else {
                search.query.to_string()
            };
            self.draw_text(
                &shown,
                text_box,
                &self.font_ui,
                palette.text_primary,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }

        // Match count badge
        let count_rect = D2D_RECT_F {
            left: input_rect.right + 4.0,
            top: rect.top,
            right: rect.right - 78.0,
            bottom: rect.bottom,
        };
        let (count_str, count_color) = if search.query.trim().is_empty() {
            (String::new(), palette.text_muted)
        } else if search.searching {
            ("...".to_string(), palette.text_muted)
        } else if search.matches.is_empty() {
            ("0 / 0".to_string(), palette.danger_text)
        } else {
            (
                format!("{} / {}", search.active_index + 1, search.matches.len()),
                palette.text_secondary,
            )
        };
        if !count_str.is_empty() {
            self.draw_text(
                &count_str,
                count_rect,
                &self.font_small,
                count_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }

        // Prev / Next / Close buttons
        let by0 = rect.top + 6.0;
        let by1 = rect.bottom - 6.0;
        let prev_r = D2D_RECT_F { left: rect.right - 76.0, top: by0, right: rect.right - 52.0, bottom: by1 };
        let next_r = D2D_RECT_F { left: rect.right - 50.0, top: by0, right: rect.right - 26.0, bottom: by1 };
        let close_r = D2D_RECT_F { left: rect.right - 25.0, top: by0, right: rect.right - 5.0, bottom: by1 };

        self.draw_icon_button(prev_r, UiAction::SearchPrev, ui, palette, false);
        self.draw_chevron_icon(prev_r, palette.icon_default, true);

        self.draw_icon_button(next_r, UiAction::SearchNext, ui, palette, false);
        self.draw_chevron_icon(next_r, palette.icon_default, false);

        self.draw_icon_button(close_r, UiAction::SearchClose, ui, palette, false);
        self.draw_close_icon(close_r, palette.icon_default, 3.8);
    }

    fn page_screen_rect(
        doc: &DocumentMeta,
        page_index: usize,
        scroll: &ScrollEngine,
        sidebar_w: f32,
        top_h: f32,
    ) -> Option<D2D_RECT_F> {
        let page = doc.pages.get(page_index)?;
        let zoom = scroll.zoom as f32;
        let content_w_scaled = (doc.max_page_width_dips + CANVAS_MARGIN_X * 2.0) * zoom;
        let pw = page.width_dips * zoom;
        let ph = page.height_dips * zoom;
        let left = sidebar_w + (content_w_scaled - pw) * 0.5 - scroll.x as f32;
        let top = top_h + page.y_offset_dips * zoom - scroll.y as f32;
        Some(D2D_RECT_F {
            left,
            top,
            right: left + pw,
            bottom: top + ph,
        })
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_floating_minibar(
        &self,
        doc: &DocumentMeta,
        sel: &TextSelectionInfo,
        last_highlight_idx: usize,
        scroll: &ScrollEngine,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        sidebar_w: f32,
        view_w: f32,
        view_h: f32,
        top_h: f32,
    ) {
        let Some(pr) = Self::page_screen_rect(doc, sel.page_index, scroll, sidebar_w, top_h) else {
            return;
        };
        if sel.rects.is_empty() {
            return;
        }
        let pw = pr.right - pr.left;
        let ph = pr.bottom - pr.top;
        let mut s_l = f32::INFINITY;
        let mut s_t = f32::INFINITY;
        let mut s_r = f32::NEG_INFINITY;
        let mut s_b = f32::NEG_INFINITY;
        for nr in &sel.rects {
            s_l = s_l.min(pr.left + nr.left * pw);
            s_t = s_t.min(pr.top + nr.top * ph);
            s_r = s_r.max(pr.left + nr.right * pw);
            s_b = s_b.max(pr.top + nr.bottom * ph);
        }
        // Hide if selection is scrolled completely out of view
        if s_b < top_h || s_t > view_h || s_r < sidebar_w || s_l > view_w {
            return;
        }

        // Compact pill: 4 swatches (4*24=96) + divider (10) + Note (58) + Copy (60) + padding (16) = 240 DIPs
        let bar_w = 240.0;
        let bar_h = 34.0;
        let center_x = (s_l + s_r) * 0.5;
        let left = (center_x - bar_w * 0.5).clamp(sidebar_w + 8.0, (view_w - bar_w - 16.0).max(sidebar_w + 8.0));

        // Focus Not Obscured: always prefer ABOVE selected text; flip BELOW only if too close to top bar
        let top = if s_t - bar_h - 10.0 >= top_h + 6.0 {
            s_t - bar_h - 10.0
        } else {
            (s_b + 10.0).min(view_h - bar_h - 12.0)
        };

        let rect = D2D_RECT_F {
            left,
            top,
            right: left + bar_w,
            bottom: top + bar_h,
        };
        ui.minibar_rect = Some(rect);

        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 9.0,
            radiusY: 9.0,
        };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(palette.surface_border);
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

        // 4 Highlight Swatches from theme::HIGHLIGHT_SWATCHES
        let mut x = left + 8.0;
        let cy = top + bar_h * 0.5;
        for (idx, &(_name, rgb)) in HIGHLIGHT_SWATCHES.iter().enumerate() {
            let sw_r = D2D_RECT_F {
                left: x,
                top: top + 5.0,
                right: x + 24.0,
                bottom: top + bar_h - 5.0,
            };
            let action = UiAction::HighlightSelection(idx);
            ui.hit_targets.push(UiHitTarget { rect: sw_r, action });
            let cx = x + 12.0;
            let hovered = ui.hovered_action == Some(action);
            if hovered {
                self.set_color(palette.icon_hover_bg);
                self.ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: 10.5,
                        radiusY: 10.5,
                    },
                    &self.brush,
                );
            }
            self.set_color(Rgba::hex(rgb, 1.0));
            self.ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: 7.2,
                    radiusY: 7.2,
                },
                &self.brush,
            );
            // Subtle crisp rim; slightly bolder when active default for 'H' hotkey
            if idx == last_highlight_idx {
                self.set_color(palette.text_primary);
                self.ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: 8.6,
                        radiusY: 8.6,
                    },
                    &self.brush,
                    1.25,
                    None,
                );
            } else {
                self.set_color(Rgba::hex(0x0F172A, 0.22));
                self.ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: 7.2,
                        radiusY: 7.2,
                    },
                    &self.brush,
                    0.9,
                    None,
                );
            }
            x += 24.0;
        }

        // Divider
        x += 4.0;
        self.set_color(palette.bar_border);
        self.ctx.DrawLine(
            D2D_POINT_2F { x, y: top + 8.0 },
            D2D_POINT_2F { x, y: top + bar_h - 8.0 },
            &self.brush,
            1.0,
            None,
        );
        x += 6.0;

        // Note button (N)
        let note_r = D2D_RECT_F {
            left: x,
            top: top + 4.0,
            right: x + 56.0,
            bottom: top + bar_h - 4.0,
        };
        self.draw_icon_button(note_r, UiAction::HighlightAndNote, ui, palette, false);
        self.draw_note_pin_icon(
            D2D_RECT_F { left: note_r.left + 2.0, top: note_r.top, right: note_r.left + 22.0, bottom: note_r.bottom },
            palette.icon_default,
        );
        self.draw_text(
            "Note",
            D2D_RECT_F { left: note_r.left + 22.0, top: note_r.top, right: note_r.right - 4.0, bottom: note_r.bottom },
            &self.font_small,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        x += 58.0;

        // Copy button (Ctrl+C)
        let copy_r = D2D_RECT_F {
            left: x,
            top: top + 4.0,
            right: left + bar_w - 6.0,
            bottom: top + bar_h - 4.0,
        };
        self.draw_icon_button(copy_r, UiAction::CopySelection, ui, palette, false);
        self.draw_copy_icon(
            D2D_RECT_F { left: copy_r.left + 2.0, top: copy_r.top, right: copy_r.left + 22.0, bottom: copy_r.bottom },
            palette.icon_default,
        );
        self.draw_text(
            "Copy",
            D2D_RECT_F { left: copy_r.left + 22.0, top: copy_r.top, right: copy_r.right - 4.0, bottom: copy_r.bottom },
            &self.font_small,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_note_popover(
        &self,
        doc: &DocumentMeta,
        pop: &PopoverUiView<'_>,
        scroll: &ScrollEngine,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        sidebar_w: f32,
        view_w: f32,
        view_h: f32,
        top_h: f32,
    ) {
        let Some(annot) = doc
            .annotations
            .iter()
            .find(|a| a.page_index == pop.page_index && a.annot_index == pop.annot_index)
        else {
            return;
        };
        let Some(pr) = Self::page_screen_rect(doc, pop.page_index, scroll, sidebar_w, top_h) else {
            return;
        };
        let pw = pr.right - pr.left;
        let ph = pr.bottom - pr.top;
        let a_l = pr.left + annot.bounds.left * pw;
        let a_r = pr.left + annot.bounds.right * pw;
        let a_t = pr.top + annot.bounds.top * ph;
        let a_b = pr.top + annot.bounds.bottom * ph;

        let pop_w = 268.0f32.min(view_w - sidebar_w - 24.0).max(216.0);
        let pop_h = 164.0;

        // Place neatly beside the annotation (prefer right -> left -> below) without obscuring it
        let left = if a_r + 14.0 + pop_w <= view_w - 14.0 {
            a_r + 14.0
        } else if a_l - 14.0 - pop_w >= sidebar_w + 10.0 {
            a_l - 14.0 - pop_w
        } else {
            ((a_l + a_r) * 0.5 - pop_w * 0.5)
                .clamp(sidebar_w + 10.0, (view_w - pop_w - 14.0).max(sidebar_w + 10.0))
        };
        let top = if a_r + 14.0 + pop_w <= view_w - 14.0 || a_l - 14.0 - pop_w >= sidebar_w + 10.0 {
            (a_t - 8.0).clamp(top_h + 10.0, (view_h - pop_h - 14.0).max(top_h + 10.0))
        } else if a_b + 10.0 + pop_h <= view_h - 12.0 {
            a_b + 10.0
        } else {
            (a_t - pop_h - 10.0).clamp(top_h + 10.0, (view_h - pop_h - 14.0).max(top_h + 10.0))
        };

        let rect = D2D_RECT_F {
            left,
            top,
            right: left + pop_w,
            bottom: top + pop_h,
        };
        ui.popover_rect = Some(rect);

        // Flat minimal card with crisp 1px hairline border (zero drop-shadow)
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: 8.0, radiusY: 8.0 };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(palette.surface_border);
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

        // Compact header: subtle 9px color dots on left + Trash & Close on right
        let header_h = 30.0;
        let cy = top + header_h * 0.5 + 1.0;
        let mut sx = left + 10.0;
        for (idx, &(_name, rgb)) in HIGHLIGHT_SWATCHES.iter().enumerate() {
            let sr = D2D_RECT_F { left: sx, top: top + 4.0, right: sx + 18.0, bottom: top + header_h - 2.0 };
            let action = UiAction::PopoverSetColor(idx);
            ui.hit_targets.push(UiHitTarget { rect: sr, action });
            let cx = sx + 9.0;
            self.set_color(Rgba::hex(rgb, 1.0));
            self.ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: 4.6,
                    radiusY: 4.6,
                },
                &self.brush,
            );
            if rgb == pop.color_rgb {
                self.set_color(palette.text_primary);
                self.ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: 6.6,
                        radiusY: 6.6,
                    },
                    &self.brush,
                    1.2,
                    None,
                );
            }
            sx += 18.0;
        }

        let close_r = D2D_RECT_F {
            left: rect.right - 28.0,
            top: top + 4.0,
            right: rect.right - 6.0,
            bottom: top + header_h - 2.0,
        };
        let del_r = D2D_RECT_F {
            left: close_r.left - 24.0,
            top: top + 4.0,
            right: close_r.left - 2.0,
            bottom: top + header_h - 2.0,
        };
        self.draw_icon_button(del_r, UiAction::PopoverDelete, ui, palette, false);
        self.draw_trash_icon(
            del_r,
            if ui.hovered_action == Some(UiAction::PopoverDelete) {
                palette.danger_text
            } else {
                palette.icon_default
            },
        );
        self.draw_icon_button(close_r, UiAction::PopoverSaveClose, ui, palette, false);
        self.draw_close_icon(close_r, palette.icon_default, 3.5);

        // Clean borderless-feel note editor (hairline border only, no bright blue frame)
        let input_r = D2D_RECT_F {
            left: left + 10.0,
            top: top + header_h + 4.0,
            right: rect.right - 10.0,
            bottom: rect.bottom - 32.0,
        };
        ui.hit_targets.push(UiHitTarget {
            rect: input_r,
            action: UiAction::PopoverInputFocus,
        });
        let input_rr = D2D1_ROUNDED_RECT { rect: input_r, radiusX: 6.0, radiusY: 6.0 };
        self.set_color(palette.input_bg);
        self.ctx.FillRoundedRectangle(&input_rr, &self.brush);
        self.set_color(palette.bar_border);
        self.ctx.DrawRoundedRectangle(&input_rr, &self.brush, 0.9, None);

        let text_pad = D2D_RECT_F {
            left: input_r.left + 9.0,
            top: input_r.top + 7.0,
            right: input_r.right - 9.0,
            bottom: input_r.bottom - 7.0,
        };
        if pop.text.is_empty() {
            let ph = if pop.caret_visible {
                "| Write a note..."
            } else {
                "  Write a note..."
            };
            self.draw_text(
                ph,
                text_pad,
                &self.font_note,
                palette.text_muted,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        } else {
            let shown = if pop.caret_visible {
                format!("{}|", pop.text)
            } else {
                pop.text.to_string()
            };
            self.draw_text(
                &shown,
                text_pad,
                &self.font_note,
                palette.text_primary,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }

        // Minimal footer: subtle hint on left + quiet pill button on right
        self.draw_text(
            "Esc to save",
            D2D_RECT_F {
                left: left + 12.0,
                top: rect.bottom - 27.0,
                right: rect.right - 70.0,
                bottom: rect.bottom - 6.0,
            },
            &self.font_small,
            palette.text_muted,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        let done_r = D2D_RECT_F {
            left: rect.right - 60.0,
            top: rect.bottom - 27.0,
            right: rect.right - 10.0,
            bottom: rect.bottom - 6.0,
        };
        ui.hit_targets.push(UiHitTarget {
            rect: done_r,
            action: UiAction::PopoverSaveClose,
        });
        let done_hov = ui.hovered_action == Some(UiAction::PopoverSaveClose);
        self.set_color(Rgba {
            a: if done_hov { 0.24 } else { 0.14 },
            ..palette.accent
        });
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: done_r, radiusX: 5.0, radiusY: 5.0 },
            &self.brush,
        );
        self.draw_text(
            "Done",
            done_r,
            &self.font_small,
            palette.accent,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_confirm_close_banner(
        &self,
        label: &str,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        sidebar_w: f32,
        view_w: f32,
        top_h: f32,
    ) {
        let bar_w = 436.0f32.min(view_w - sidebar_w - 24.0).max(280.0);
        let bar_h = 40.0;
        let left = sidebar_w + ((view_w - sidebar_w) - bar_w) * 0.5;
        let top = top_h + 10.0;
        let rect = D2D_RECT_F { left, top, right: left + bar_w, bottom: top + bar_h };
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: 10.0, radiusY: 10.0 };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(palette.dirty_dot);
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.3, None);

        self.draw_text(
            label,
            D2D_RECT_F { left: left + 12.0, top, right: rect.right - 184.0, bottom: rect.bottom },
            &self.font_small,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        let by0 = top + 7.0;
        let by1 = rect.bottom - 7.0;
        let save_r = D2D_RECT_F { left: rect.right - 180.0, top: by0, right: rect.right - 122.0, bottom: by1 };
        let disc_r = D2D_RECT_F { left: rect.right - 116.0, top: by0, right: rect.right - 60.0, bottom: by1 };
        let canc_r = D2D_RECT_F { left: rect.right - 54.0, top: by0, right: rect.right - 8.0, bottom: by1 };

        ui.hit_targets.push(UiHitTarget { rect: save_r, action: UiAction::ConfirmSaveAndClose });
        self.set_color(palette.accent);
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: save_r, radiusX: 5.0, radiusY: 5.0 },
            &self.brush,
        );
        self.draw_text("Save", save_r, &self.font_small, Rgba::hex(0xFFFFFF, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER);

        self.draw_icon_button(disc_r, UiAction::ConfirmDiscardAndClose, ui, palette, false);
        self.draw_text("Discard", disc_r, &self.font_small, palette.danger_text, DWRITE_TEXT_ALIGNMENT_CENTER);

        self.draw_icon_button(canc_r, UiAction::ConfirmCancel, ui, palette, false);
        self.draw_text("Cancel", canc_r, &self.font_small, palette.text_secondary, DWRITE_TEXT_ALIGNMENT_CENTER);
    }

    unsafe fn draw_action_tooltip(
        &self,
        ui: &UiFrameState,
        palette: &ThemePalette,
        view_w: f32,
        view_h: f32,
    ) {
        let Some(action) = ui.hovered_action else {
            return;
        };
        let Some(label) = action.tooltip() else {
            return;
        };
        let Some(anchor) = ui
            .hit_targets
            .iter()
            .rev()
            .find(|t| t.action == action)
            .map(|t| t.rect)
        else {
            return;
        };

        // Measure exact text width with DirectWrite for crisp tight padding
        let wide: Vec<u16> = label.encode_utf16().collect();
        let text_w = if let Ok(layout) =
            self.dwrite
                .CreateTextLayout(&wide, &self.font_small, 420.0, 24.0)
        {
            let mut m = std::mem::zeroed();
            if layout.GetMetrics(&mut m).is_ok() {
                m.widthIncludingTrailingWhitespace.ceil()
            } else {
                label.chars().count() as f32 * 6.4
            }
        } else {
            label.chars().count() as f32 * 6.4
        };

        let pad_x = 10.0;
        let tip_w = (text_w + pad_x * 2.0).clamp(64.0, (view_w - 16.0).max(64.0));
        let tip_h = 26.0;
        let anchor_cx = (anchor.left + anchor.right) * 0.5;
        let mut tip_left = (anchor_cx - tip_w * 0.5).clamp(8.0, (view_w - tip_w - 8.0).max(8.0));
        if tip_left + tip_w > view_w - 8.0 {
            tip_left = (view_w - tip_w - 8.0).max(8.0);
        }

        // Place below top-bar icons, and above bottom status-pill icons
        let place_above = anchor.bottom > view_h * 0.65;
        let tip_top = if place_above {
            (anchor.top - tip_h - 8.0).max(8.0)
        } else {
            (anchor.bottom + 8.0).min((view_h - tip_h - 8.0).max(8.0))
        };

        let tip_r = D2D_RECT_F {
            left: tip_left,
            top: tip_top,
            right: tip_left + tip_w,
            bottom: tip_top + tip_h,
        };
        let shadow_r = D2D_RECT_F {
            left: tip_r.left,
            top: tip_r.top + 2.5,
            right: tip_r.right,
            bottom: tip_r.bottom + 2.5,
        };
        self.set_color(Rgba::hex(0x000000, 0.28));
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: shadow_r,
                radiusX: 6.0,
                radiusY: 6.0,
            },
            &self.brush,
        );
        let rr = D2D1_ROUNDED_RECT {
            rect: tip_r,
            radiusX: 6.0,
            radiusY: 6.0,
        };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(palette.surface_border);
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);
        self.draw_text(
            label,
            tip_r,
            &self.font_small,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }

    unsafe fn draw_toast_pill(
        &self,
        ui: &UiFrameState,
        palette: &ThemePalette,
        sidebar_w: f32,
        view_w: f32,
        view_h: f32,
    ) {
        let Some((ref text, kind)) = ui.toast_message else {
            return;
        };
        let alpha = ui.toast_alpha.clamp(0.0, 1.0);
        if alpha <= 0.02 {
            return;
        }
        let est_w = (text.chars().count() as f32 * 6.8 + 40.0).clamp(130.0, 420.0);
        let pill_h = 28.0;
        let cx = sidebar_w + (view_w - sidebar_w) * 0.5;
        let rect = D2D_RECT_F {
            left: cx - est_w * 0.5,
            top: view_h - pill_h - 16.0,
            right: cx + est_w * 0.5,
            bottom: view_h - 16.0,
        };
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: 14.0, radiusY: 14.0 };
        self.set_color(Rgba { a: palette.pill_bg.a * alpha, ..palette.pill_bg });
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(Rgba { a: palette.pill_border.a * alpha, ..palette.pill_border });
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

        let dot_c = match kind {
            ToastKind::Success => palette.success_dot,
            ToastKind::Error => palette.danger_text,
            ToastKind::Info => palette.accent,
        };
        self.set_color(Rgba { a: dot_c.a * alpha, ..dot_c });
        self.ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: rect.left + 14.0, y: (rect.top + rect.bottom) * 0.5 },
                radiusX: 3.5,
                radiusY: 3.5,
            },
            &self.brush,
        );
        self.draw_text(
            text,
            D2D_RECT_F { left: rect.left + 24.0, top: rect.top, right: rect.right - 12.0, bottom: rect.bottom },
            &self.font_small,
            Rgba { a: palette.pill_text.a * alpha, ..palette.pill_text },
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
    }

    unsafe fn draw_sticky_badge(
        &self,
        rect: D2D_RECT_F,
        color_rgb: u32,
        active: bool,
        palette: &ThemePalette,
    ) {
        let w = rect.right - rect.left;
        let rad = (w * 0.22).clamp(2.5, 5.0);
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: rad, radiusY: rad };
        self.set_color(Rgba::hex(color_rgb, 0.96));
        self.ctx.FillRoundedRectangle(&rr, &self.brush);

        self.set_color(if active {
            palette.accent
        } else {
            Rgba::hex(0x0F172A, 0.42)
        });
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, if active { 1.8 } else { 1.1 }, None);

        // Two crisp vector note lines inside the pin (dark ink for >=4.5:1 contrast on pastel swatch)
        let pad_x = w * 0.24;
        let y1 = rect.top + w * 0.38;
        let y2 = rect.top + w * 0.62;
        self.set_color(Rgba::hex(0x0F172A, 0.68));
        self.ctx.DrawLine(
            D2D_POINT_2F { x: rect.left + pad_x, y: y1 },
            D2D_POINT_2F { x: rect.right - pad_x, y: y1 },
            &self.brush,
            1.2,
            None,
        );
        self.ctx.DrawLine(
            D2D_POINT_2F { x: rect.left + pad_x, y: y2 },
            D2D_POINT_2F { x: rect.right - pad_x * 1.4, y: y2 },
            &self.brush,
            1.2,
            None,
        );
    }

    unsafe fn draw_icon_button(
        &self,
        rect: D2D_RECT_F,
        action: UiAction,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        active: bool,
    ) {
        ui.hit_targets.push(UiHitTarget { rect, action });
        let is_pressed = ui.pressed_action == Some(action);
        let is_hovered = ui.hovered_action == Some(action);
        let bg = if active || is_pressed {
            Some(palette.icon_active_bg)
        } else if is_hovered {
            Some(palette.icon_hover_bg)
        } else {
            None
        };
        if let Some(c) = bg {
            self.set_color(c);
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect, radiusX: 5.0, radiusY: 5.0 },
                &self.brush,
            );
        }
    }

    unsafe fn draw_scrollbar(
        &self,
        scroll: &ScrollEngine,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        view_w: f32,
        view_h: f32,
        top_h: f32,
    ) {
        if scroll.max_y <= 1.0 {
            return;
        }
        let canvas_h = (view_h - top_h).max(1.0);
        let total_h = scroll.max_y as f32 + canvas_h;
        let track_top = top_h + 6.0;
        let track_bot = view_h - 6.0;
        let track_h = (track_bot - track_top).max(20.0);

        let ratio = (canvas_h / total_h).clamp(0.05, 1.0);
        let thumb_h = (track_h * ratio).clamp(32.0, track_h);
        let frac = (scroll.y / scroll.max_y).clamp(0.0, 1.0) as f32;
        let thumb_y = track_top + frac * (track_h - thumb_h);

        let wide = ui.scrollbar_hover || ui.scrollbar_dragging;
        let w = if wide { 8.0 } else { 4.5 };
        let right = view_w - 4.0;
        let left = right - w;

        ui.scrollbar_track_rect = Some(D2D_RECT_F {
            left: view_w - SCROLLBAR_HIT_WIDTH,
            top: track_top,
            right: view_w,
            bottom: track_bot,
        });
        let thumb_rect = D2D_RECT_F {
            left,
            top: thumb_y,
            right,
            bottom: thumb_y + thumb_h,
        };
        ui.scrollbar_thumb_rect = Some(thumb_rect);

        if wide {
            self.set_color(palette.scrollbar_track);
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left, top: track_top, right, bottom: track_bot },
                    radiusX: 4.0,
                    radiusY: 4.0,
                },
                &self.brush,
            );
        }

        self.set_color(if wide {
            palette.scrollbar_thumb_hover
        } else {
            palette.scrollbar_thumb
        });
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: thumb_rect,
                radiusX: w * 0.5,
                radiusY: w * 0.5,
            },
            &self.brush,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_status_pill(
        &self,
        doc: &DocumentMeta,
        p3: &Phase3UiView,
        scroll: &ScrollEngine,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        sidebar_w: f32,
        view_w: f32,
        view_h: f32,
    ) {
        let alpha = ui.status_pill_alpha.clamp(0.0, 1.0);
        if alpha <= 0.02 {
            return;
        }

        let top_h = if ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
        let center_unscaled =
            ((scroll.y as f32) + (view_h - top_h) * 0.5) / (scroll.zoom as f32).max(0.05);
        let cur_page = doc.current_page_at(center_unscaled) + 1;
        let total_pages = doc.pages.len().max(1);
        let zoom_pct = (scroll.target_zoom * 100.0).round() as i32;

        let page_str = format!("{cur_page} / {total_pages}");
        let zoom_str = format!("{zoom_pct}%");
        let page_text_w = (page_str.len() as f32 * 6.8).max(38.0);
        let fps_w = if ui.show_fps { 58.0 } else { 0.0 };

        // Capsule layout (bottom-right docked, clear of scrollbar):
        // [ < ]  page/total  [ > ]  |  [ - ]  zoom%  [ + ]  [ Fit ] [ Layout ] [ Rotate ] (optional fps)
        let pill_h = 34.0;
        let pill_w = 8.0 + 24.0 + page_text_w + 10.0 + 24.0 + 13.0 + 24.0 + 42.0 + 24.0 + 6.0 + 26.0 + 2.0 + 26.0 + 2.0 + 26.0 + fps_w + 8.0;
        let left = (view_w - pill_w - 22.0).max(sidebar_w + 12.0);
        let top = view_h - pill_h - 16.0;
        let rect = D2D_RECT_F {
            left,
            top,
            right: left + pill_w,
            bottom: top + pill_h,
        };
        ui.status_pill_rect = Some(rect);

        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 17.0,
            radiusY: 17.0,
        };
        self.set_color(Rgba {
            a: palette.pill_bg.a * alpha,
            ..palette.pill_bg
        });
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(Rgba {
            a: palette.pill_border.a * alpha,
            ..palette.pill_border
        });
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

        let interactive = alpha > 0.15;
        let cy = (top + rect.bottom) * 0.5;
        let mut x = left + 8.0;

        // 1. Prev page circular chip
        let prev_r = D2D_RECT_F { left: x, top: cy - 12.0, right: x + 24.0, bottom: cy + 12.0 };
        if interactive {
            ui.hit_targets.push(UiHitTarget { rect: prev_r, action: UiAction::PrevPage });
        }
        let prev_hover = ui.hovered_action == Some(UiAction::PrevPage);
        let prev_press = ui.pressed_action == Some(UiAction::PrevPage);
        let chip_bg = if prev_press {
            palette.icon_active_bg
        } else if prev_hover {
            palette.icon_hover_bg
        } else {
            Rgba { a: 0.14 * alpha, ..palette.text_primary }
        };
        self.set_color(Rgba { a: chip_bg.a * alpha, ..chip_bg });
        self.ctx.FillEllipse(
            &D2D1_ELLIPSE { point: D2D_POINT_2F { x: x + 12.0, y: cy }, radiusX: 11.5, radiusY: 11.5 },
            &self.brush,
        );
        let prev_col = if cur_page <= 1 {
            Rgba { a: 0.35 * alpha, ..palette.pill_text }
        } else {
            Rgba { a: palette.accent.a * alpha, ..palette.accent }
        };
        self.draw_chevron_horiz_icon(prev_r, prev_col, false);
        x += 24.0;

        // 2. Page indicator
        let pg_r = D2D_RECT_F { left: x + 4.0, top, right: x + 4.0 + page_text_w, bottom: rect.bottom };
        self.draw_text(
            &page_str,
            pg_r,
            &self.font_small,
            Rgba { a: palette.pill_text.a * alpha, ..palette.pill_text },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        x += page_text_w + 10.0;

        // 3. Next page circular chip
        let next_r = D2D_RECT_F { left: x, top: cy - 12.0, right: x + 24.0, bottom: cy + 12.0 };
        if interactive {
            ui.hit_targets.push(UiHitTarget { rect: next_r, action: UiAction::NextPage });
        }
        let next_hover = ui.hovered_action == Some(UiAction::NextPage);
        let next_press = ui.pressed_action == Some(UiAction::NextPage);
        let next_bg = if next_press {
            palette.icon_active_bg
        } else if next_hover {
            palette.icon_hover_bg
        } else {
            Rgba { a: 0.14 * alpha, ..palette.text_primary }
        };
        self.set_color(Rgba { a: next_bg.a * alpha, ..next_bg });
        self.ctx.FillEllipse(
            &D2D1_ELLIPSE { point: D2D_POINT_2F { x: x + 12.0, y: cy }, radiusX: 11.5, radiusY: 11.5 },
            &self.brush,
        );
        let next_col = if cur_page >= total_pages {
            Rgba { a: 0.35 * alpha, ..palette.pill_text }
        } else {
            Rgba { a: palette.accent.a * alpha, ..palette.accent }
        };
        self.draw_chevron_horiz_icon(next_r, next_col, true);
        x += 24.0;

        // 4. Vertical divider
        self.set_color(Rgba { a: palette.pill_border.a * alpha, ..palette.pill_border });
        self.ctx.DrawLine(
            D2D_POINT_2F { x: x + 6.5, y: cy - 8.0 },
            D2D_POINT_2F { x: x + 6.5, y: cy + 8.0 },
            &self.brush,
            1.0,
            None,
        );
        x += 13.0;

        // 5. Zoom Out (-)
        let zm_r = D2D_RECT_F { left: x, top: cy - 12.0, right: x + 24.0, bottom: cy + 12.0 };
        if interactive {
            self.draw_icon_button(zm_r, UiAction::ZoomOut, ui, palette, false);
        }
        self.draw_minus_icon(zm_r, Rgba { a: palette.pill_text.a * 0.85 * alpha, ..palette.pill_text });
        x += 24.0;

        // 6. Zoom % (click to reset 100%)
        let z_r = D2D_RECT_F { left: x, top: cy - 12.0, right: x + 42.0, bottom: cy + 12.0 };
        if interactive {
            self.draw_icon_button(z_r, UiAction::ZoomReset, ui, palette, false);
        }
        self.draw_text(
            &zoom_str,
            z_r,
            &self.font_small,
            Rgba { a: palette.pill_text.a * alpha, ..palette.pill_text },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
        x += 42.0;

        // 7. Zoom In (+)
        let zp_r = D2D_RECT_F { left: x, top: cy - 12.0, right: x + 24.0, bottom: cy + 12.0 };
        if interactive {
            self.draw_icon_button(zp_r, UiAction::ZoomIn, ui, palette, false);
        }
        self.draw_plus_icon_sized(zp_r, Rgba { a: palette.pill_text.a * 0.85 * alpha, ..palette.pill_text }, 4.2);
        x += 30.0;

        // 8. Fit Width toggle icon (page frame with bottom bar, active accent when in Fit mode)
        let fit_r = D2D_RECT_F { left: x, top: cy - 12.0, right: x + 26.0, bottom: cy + 12.0 };
        if interactive {
            self.draw_icon_button(fit_r, UiAction::FitWidth, ui, palette, p3.fit_active);
        }
        let fit_col = if p3.fit_active {
            Rgba { a: palette.accent.a * alpha, ..palette.accent }
        } else {
            Rgba { a: palette.pill_text.a * 0.90 * alpha, ..palette.pill_text }
        };
        let fx = (fit_r.left + fit_r.right) * 0.5;
        let fy = (fit_r.top + fit_r.bottom) * 0.5;
        let frame_r = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: fx - 6.5, top: fy - 5.5, right: fx + 6.5, bottom: fy + 5.5 },
            radiusX: 1.8,
            radiusY: 1.8,
        };
        self.set_color(fit_col);
        self.ctx.DrawRoundedRectangle(&frame_r, &self.brush, 1.45, None);
        self.ctx.FillRectangle(
            &D2D_RECT_F { left: fx - 6.0, top: fy + 2.2, right: fx + 6.0, bottom: fy + 5.2 },
            &self.brush,
        );
        x += 28.0;

        // 8b. Layout Mode toggle icon (Single / Facing 2-Page / Book Spread, shortcut V)
        let lay_r = D2D_RECT_F { left: x, top: cy - 12.0, right: x + 26.0, bottom: cy + 12.0 };
        let lay_active = doc.layout_mode != crate::pdf_engine::PageLayoutMode::Single;
        if interactive {
            self.draw_icon_button(lay_r, UiAction::CycleLayoutMode, ui, palette, lay_active);
        }
        let lay_col = if lay_active {
            Rgba { a: palette.accent.a * alpha, ..palette.accent }
        } else {
            Rgba { a: palette.pill_text.a * 0.90 * alpha, ..palette.pill_text }
        };
        let lx = (lay_r.left + lay_r.right) * 0.5;
        let ly = (lay_r.top + lay_r.bottom) * 0.5;
        self.set_color(lay_col);
        match doc.layout_mode {
            crate::pdf_engine::PageLayoutMode::Single => {
                self.ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left: lx - 4.5, top: ly - 5.8, right: lx + 4.5, bottom: ly + 5.8 },
                        radiusX: 1.4,
                        radiusY: 1.4,
                    },
                    &self.brush,
                    1.4,
                    None,
                );
            }
            crate::pdf_engine::PageLayoutMode::Facing => {
                self.ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left: lx - 7.0, top: ly - 5.5, right: lx - 0.8, bottom: ly + 5.5 },
                        radiusX: 1.2,
                        radiusY: 1.2,
                    },
                    &self.brush,
                    1.35,
                    None,
                );
                self.ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left: lx + 0.8, top: ly - 5.5, right: lx + 7.0, bottom: ly + 5.5 },
                        radiusX: 1.2,
                        radiusY: 1.2,
                    },
                    &self.brush,
                    1.35,
                    None,
                );
            }
            crate::pdf_engine::PageLayoutMode::Book => {
                self.ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left: lx - 7.0, top: ly - 5.5, right: lx + 7.0, bottom: ly + 5.5 },
                        radiusX: 1.6,
                        radiusY: 1.6,
                    },
                    &self.brush,
                    1.35,
                    None,
                );
                self.ctx.DrawLine(
                    D2D_POINT_2F { x: lx, y: ly - 5.2 },
                    D2D_POINT_2F { x: lx, y: ly + 5.2 },
                    &self.brush,
                    1.3,
                    None,
                );
            }
        }
        x += 28.0;

        // 8c. Rotate 90° CW button (shortcut R / Shift+R)
        let rot_r = D2D_RECT_F { left: x, top: cy - 12.0, right: x + 26.0, bottom: cy + 12.0 };
        let rot_active = (doc.rotation_quadrants & 3) != 0;
        if interactive {
            self.draw_icon_button(rot_r, UiAction::RotateCw, ui, palette, rot_active);
        }
        let rot_col = if rot_active {
            Rgba { a: palette.accent.a * alpha, ..palette.accent }
        } else {
            Rgba { a: palette.pill_text.a * 0.90 * alpha, ..palette.pill_text }
        };
        let rx = (rot_r.left + rot_r.right) * 0.5;
        let ry = (rot_r.top + rot_r.bottom) * 0.5;
        self.set_color(rot_col);
        self.ctx.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: rx, y: ry + 0.5 },
                radiusX: 4.8,
                radiusY: 4.8,
            },
            &self.brush,
            1.35,
            None,
        );
        self.ctx.DrawLine(
            D2D_POINT_2F { x: rx + 2.2, y: ry - 6.2 },
            D2D_POINT_2F { x: rx + 5.2, y: ry - 3.6 },
            &self.brush,
            1.4,
            None,
        );
        self.ctx.DrawLine(
            D2D_POINT_2F { x: rx + 5.2, y: ry - 3.6 },
            D2D_POINT_2F { x: rx + 2.0, y: ry - 2.2 },
            &self.brush,
            1.4,
            None,
        );
        x += 26.0;

        // 9. Optional FPS indicator
        if ui.show_fps {
            let fps_label = format!("{} fps", ui.fps_smoothed.round() as i32);
            let fps_r = D2D_RECT_F { left: x + 4.0, top, right: x + fps_w, bottom: rect.bottom };
            self.draw_text(
                &fps_label,
                fps_r,
                &self.font_small,
                Rgba { a: palette.text_muted.a * alpha, ..palette.text_muted },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }

    unsafe fn draw_theme_popover(
        &self,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        view_w: f32,
        top_h: f32,
    ) {
        let pop_w = 248.0;
        let pop_h = 250.0;
        let left = (view_w - pop_w - 42.0).max(12.0);
        let top = top_h + 8.0;
        let rect = D2D_RECT_F { left, top, right: left + pop_w, bottom: top + pop_h };
        ui.theme_popover_rect = Some(rect);

        let rr = D2D1_ROUNDED_RECT { rect, radiusX: 10.0, radiusY: 10.0 };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(palette.surface_border);
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

        // Header: "Theme" + subtle "T" shortcut hint
        self.draw_text(
            "Theme",
            D2D_RECT_F { left: left + 16.0, top: top + 12.0, right: left + pop_w - 44.0, bottom: top + 32.0 },
            &self.font_ui_bold,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        self.draw_text(
            "T",
            D2D_RECT_F { left: left + pop_w - 38.0, top: top + 13.0, right: left + pop_w - 16.0, bottom: top + 31.0 },
            &self.font_small,
            palette.text_muted,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );

        // 2x2 visual theme preview grid (Light, Warm Paper, Dark, Darker)
        let themes = [
            ThemeMode::Light,
            ThemeMode::WarmPaper,
            ThemeMode::Dark,
            ThemeMode::Darker,
        ];
        let pad_x = 16.0;
        let gap = 8.0;
        let card_w = (pop_w - pad_x * 2.0 - gap) * 0.5;
        let card_h = 66.0;
        let grid_top = top + 40.0;

        for (i, &mode) in themes.iter().enumerate() {
            let col = (i % 2) as f32;
            let row = (i / 2) as f32;
            let cx0 = left + pad_x + col * (card_w + gap);
            let cy0 = grid_top + row * (card_h + gap);
            let card_r = D2D_RECT_F {
                left: cx0,
                top: cy0,
                right: cx0 + card_w,
                bottom: cy0 + card_h,
            };
            let action = UiAction::SelectTheme(mode);
            let selected = ui.theme_mode == mode;
            let hovered = ui.hovered_action == Some(action);
            ui.hit_targets.push(UiHitTarget { rect: card_r, action });

            let tp = ThemePalette::for_mode(mode);
            let preview_h = 42.0;

            // Card outer fill (footer background)
            let footer_bg = if selected {
                palette.accent_soft
            } else if hovered {
                palette.icon_hover_bg
            } else {
                palette.input_bg
            };
            let card_rr = D2D1_ROUNDED_RECT { rect: card_r, radiusX: 7.0, radiusY: 7.0 };
            self.set_color(footer_bg);
            self.ctx.FillRoundedRectangle(&card_rr, &self.brush);

            // Clipped mini app preview inside top 42px of the card with smooth rounded top corners
            let prev_r = D2D_RECT_F {
                left: cx0 + 0.5,
                top: cy0 + 0.5,
                right: cx0 + card_w - 0.5,
                bottom: cy0 + preview_h,
            };
            let clip_geo = self
                .d2d_factory
                .CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx0 + 0.5,
                        top: cy0 + 0.5,
                        right: cx0 + card_w - 0.5,
                        bottom: cy0 + card_h - 0.5,
                    },
                    radiusX: 6.5,
                    radiusY: 6.5,
                })
                .ok();
            if let Some(ref geo) = clip_geo {
                let mut lp = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: prev_r,
                    geometricMask: std::mem::ManuallyDrop::new(Some(geo.clone().into())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                self.ctx.PushLayer(&lp, None);
                std::mem::ManuallyDrop::drop(&mut lp.geometricMask);
            } else {
                self.ctx.PushAxisAlignedClip(&prev_r, D2D1_ANTIALIAS_MODE_ALIASED);
            }

            // Mini canvas
            self.set_color(tp.canvas_bg);
            self.ctx.FillRectangle(&prev_r, &self.brush);

            // Mini top chrome bar + active tab
            let mini_bar = D2D_RECT_F {
                left: prev_r.left,
                top: prev_r.top,
                right: prev_r.right,
                bottom: prev_r.top + 10.0,
            };
            self.set_color(tp.bar_bg);
            self.ctx.FillRectangle(&mini_bar, &self.brush);
            let mini_tab = D2D_RECT_F {
                left: prev_r.left + 8.0,
                top: prev_r.top + 2.5,
                right: prev_r.left + 40.0,
                bottom: prev_r.top + 10.5,
            };
            self.set_color(tp.tab_active_bg);
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: mini_tab, radiusX: 2.5, radiusY: 2.5 },
                &self.brush,
            );
            self.set_color(tp.bar_border);
            self.ctx.DrawLine(
                D2D_POINT_2F { x: prev_r.left, y: prev_r.top + 10.0 },
                D2D_POINT_2F { x: prev_r.right, y: prev_r.top + 10.0 },
                &self.brush,
                0.75,
                None,
            );

            // Mini document page sheet inside canvas (reflects Night Invert on dark themes!)
            let pw = 48.0;
            let px0 = cx0 + (card_w - pw) * 0.5;
            let py0 = prev_r.top + 14.0;
            let mini_page = D2D_RECT_F {
                left: px0,
                top: py0,
                right: px0 + pw,
                bottom: prev_r.bottom + 2.0,
            };
            let ivory_preview = ui.page_paper == PagePaper::Ivory || mode == ThemeMode::WarmPaper;
            let page_fill = if ivory_preview {
                Rgba::hex(0xF6F0E1, 1.0)
            } else {
                Rgba::hex(0xFFFFFF, 1.0)
            };
            let line_col = Rgba::hex(0x475569, 0.42);
            self.set_color(page_fill);
            self.ctx.FillRectangle(&mini_page, &self.brush);
            self.set_color(tp.page_border);
            self.ctx.DrawRectangle(&mini_page, &self.brush, 0.75, None);

            // Three crisp micro text lines on mini page
            self.set_color(line_col);
            self.ctx.DrawLine(
                D2D_POINT_2F { x: px0 + 7.0, y: py0 + 7.5 },
                D2D_POINT_2F { x: px0 + pw - 14.0, y: py0 + 7.5 },
                &self.brush,
                1.6,
                None,
            );
            self.ctx.DrawLine(
                D2D_POINT_2F { x: px0 + 7.0, y: py0 + 13.0 },
                D2D_POINT_2F { x: px0 + pw - 8.0, y: py0 + 13.0 },
                &self.brush,
                1.2,
                None,
            );
            self.ctx.DrawLine(
                D2D_POINT_2F { x: px0 + 7.0, y: py0 + 18.0 },
                D2D_POINT_2F { x: px0 + pw - 18.0, y: py0 + 18.0 },
                &self.brush,
                1.2,
                None,
            );

            if clip_geo.is_some() {
                self.ctx.PopLayer();
            } else {
                self.ctx.PopAxisAlignedClip();
            }

            // Divider between preview and label footer
            self.set_color(palette.bar_border);
            self.ctx.DrawLine(
                D2D_POINT_2F { x: cx0 + 1.0, y: cy0 + preview_h },
                D2D_POINT_2F { x: cx0 + card_w - 1.0, y: cy0 + preview_h },
                &self.brush,
                0.75,
                None,
            );

            // Theme label + active checkmark
            self.draw_text(
                mode.display_name(),
                D2D_RECT_F {
                    left: cx0 + 8.0,
                    top: cy0 + preview_h,
                    right: cx0 + card_w - if selected { 22.0 } else { 8.0 },
                    bottom: cy0 + card_h,
                },
                if selected { &self.font_tab_bold } else { &self.font_small },
                if selected { palette.text_primary } else { palette.text_secondary },
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            if selected {
                self.draw_check_icon(
                    cx0 + card_w - 12.0,
                    cy0 + preview_h + (card_h - preview_h) * 0.5,
                    palette.accent,
                );
            }

            // Crisp outer border (accent when selected)
            self.set_color(if selected {
                palette.accent
            } else if hovered {
                palette.text_muted
            } else {
                palette.surface_border
            });
            self.ctx.DrawRoundedRectangle(
                &card_rr,
                &self.brush,
                if selected { 1.6 } else { 1.0 },
                None,
            );
        }

        // Hairline divider above Page Paper selector
        let div_y = grid_top + card_h * 2.0 + gap + 12.0;
        self.set_color(palette.bar_border);
        self.ctx.DrawLine(
            D2D_POINT_2F { x: left + 16.0, y: div_y },
            D2D_POINT_2F { x: left + pop_w - 16.0, y: div_y },
            &self.brush,
            1.0,
            None,
        );

        // Page Paper selector row: White vs Ivory (works on Dark/Darker backgrounds too!)
        let row_r = D2D_RECT_F {
            left: left + 16.0,
            top: div_y + 10.0,
            right: left + pop_w - 16.0,
            bottom: div_y + 40.0,
        };
        self.draw_text(
            "Page paper",
            D2D_RECT_F {
                left: row_r.left,
                top: row_r.top,
                right: row_r.left + 84.0,
                bottom: row_r.bottom,
            },
            &self.font_ui,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        let pill_gap = 6.0;
        let pill_w = 64.0;
        let pill_h = 26.0;
        let pill_top = (row_r.top + row_r.bottom - pill_h) * 0.5;
        let ivory_r = D2D_RECT_F {
            left: row_r.right - pill_w,
            top: pill_top,
            right: row_r.right,
            bottom: pill_top + pill_h,
        };
        let white_r = D2D_RECT_F {
            left: ivory_r.left - pill_gap - pill_w,
            top: pill_top,
            right: ivory_r.left - pill_gap,
            bottom: pill_top + pill_h,
        };

        for (paper, label, swatch, pr) in [
            (PagePaper::White, "White", Rgba::hex(0xFFFFFF, 1.0), white_r),
            (PagePaper::Ivory, "Ivory", Rgba::hex(0xF6F0E1, 1.0), ivory_r),
        ] {
            let action = UiAction::SelectPagePaper(paper);
            ui.hit_targets.push(UiHitTarget { rect: pr, action });
            let selected = ui.page_paper == paper;
            let hovered = ui.hovered_action == Some(action);
            let rr = D2D1_ROUNDED_RECT { rect: pr, radiusX: 6.0, radiusY: 6.0 };
            self.set_color(if selected {
                palette.accent_soft
            } else if hovered {
                palette.icon_hover_bg
            } else {
                palette.input_bg
            });
            self.ctx.FillRoundedRectangle(&rr, &self.brush);
            self.set_color(if selected { palette.accent } else { palette.surface_border });
            self.ctx.DrawRoundedRectangle(&rr, &self.brush, if selected { 1.4 } else { 0.9 }, None);

            // Color swatch dot
            let dot_cx = pr.left + 12.0;
            let dot_cy = (pr.top + pr.bottom) * 0.5;
            self.set_color(swatch);
            self.ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: dot_cx, y: dot_cy },
                    radiusX: 5.0,
                    radiusY: 5.0,
                },
                &self.brush,
            );
            self.set_color(palette.surface_border);
            self.ctx.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: dot_cx, y: dot_cy },
                    radiusX: 5.0,
                    radiusY: 5.0,
                },
                &self.brush,
                0.8,
                None,
            );

            self.draw_text(
                label,
                D2D_RECT_F {
                    left: pr.left + 21.0,
                    top: pr.top,
                    right: pr.right - 4.0,
                    bottom: pr.bottom,
                },
                if selected { &self.font_tab_bold } else { &self.font_small },
                if selected { palette.text_primary } else { palette.text_secondary },
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
        }
    }

    unsafe fn draw_contrast_icon(&self, cx: f32, cy: f32, r: f32, color: Rgba) {
        let box_r = D2D_RECT_F { left: cx - r, top: cy - r, right: cx + r, bottom: cy + r };
        self.draw_wonder_icon(WonderIcon::Contrast, box_r, (r * 2.15).max(14.0), color);
    }

    unsafe fn draw_chevron_down(&self, cx: f32, cy: f32, color: Rgba) {
        let box_r = D2D_RECT_F { left: cx - 6.0, top: cy - 6.0, right: cx + 6.0, bottom: cy + 6.0 };
        self.draw_wonder_icon(WonderIcon::ChevronDown, box_r, 12.0, color);
    }

    unsafe fn draw_check_icon(&self, cx: f32, cy: f32, color: Rgba) {
        let box_r = D2D_RECT_F { left: cx - 7.0, top: cy - 7.0, right: cx + 7.0, bottom: cy + 7.0 };
        self.draw_wonder_icon(WonderIcon::Check, box_r, 14.0, color);
    }

    unsafe fn draw_tuning_popover(
        &self,
        scroll: &ScrollEngine,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        view_w: f32,
        top_h: f32,
    ) {
        let pop_w = 276.0;
        let pop_h = 232.0;
        let left = (view_w - pop_w - 12.0).max(12.0);
        let top = top_h + 8.0;
        let rect = D2D_RECT_F { left, top, right: left + pop_w, bottom: top + pop_h };
        ui.tuning_popover_rect = Some(rect);

        let rr = D2D1_ROUNDED_RECT { rect, radiusX: 10.0, radiusY: 10.0 };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(palette.surface_border);
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

        self.draw_text(
            "Smooth Scroll Physics (120Hz)",
            D2D_RECT_F { left: left + 16.0, top: top + 12.0, right: left + pop_w - 16.0, bottom: top + 34.0 },
            &self.font_ui_bold,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        let presets = [
            ScrollPreset::DrawboardSilky,
            ScrollPreset::UltraGlide,
            ScrollPreset::SnappySumatra,
            ScrollPreset::Off,
        ];
        let btn_w = (pop_w - 32.0 - 18.0) / 4.0;
        let py = top + 42.0;
        for (i, preset) in presets.iter().enumerate() {
            let bx = left + 16.0 + (i as f32) * (btn_w + 6.0);
            let br = D2D_RECT_F { left: bx, top: py, right: bx + btn_w, bottom: py + 26.0 };
            let selected = scroll.params.preset == *preset;
            let action = UiAction::SelectPreset(*preset);
            ui.hit_targets.push(UiHitTarget { rect: br, action });
            let bg = if selected {
                palette.accent
            } else if ui.hovered_action == Some(action) {
                palette.icon_hover_bg
            } else {
                palette.canvas_bg
            };
            self.set_color(bg);
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: br, radiusX: 6.0, radiusY: 6.0 },
                &self.brush,
            );
            self.draw_text(
                preset.label(),
                br,
                &self.font_small,
                if selected { Rgba::hex(0xFFFFFF, 1.0) } else { palette.text_primary },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }

        let s_norm = ((scroll.params.wheel_smooth_s - 0.02) / 0.22).clamp(0.0, 1.0) as f32;
        self.draw_slider_row(
            left + 16.0,
            top + 84.0,
            pop_w - 32.0,
            "Smoothness",
            &format!("{} ms", (scroll.params.wheel_smooth_s * 1000.0).round() as i32),
            s_norm,
            UiAction::SliderSmoothness,
            ui,
            palette,
        );

        let w_norm = ((scroll.params.wheel_step_dips - 60.0) / 160.0).clamp(0.0, 1.0) as f32;
        self.draw_slider_row(
            left + 16.0,
            top + 132.0,
            pop_w - 32.0,
            "Wheel Distance",
            &format!("{} px", scroll.params.wheel_step_dips.round() as i32),
            w_norm,
            UiAction::SliderWheelSpeed,
            ui,
            palette,
        );

        let t_norm = ((scroll.params.touchpad_gain - 0.5) / 1.5).clamp(0.0, 1.0) as f32;
        self.draw_slider_row(
            left + 16.0,
            top + 180.0,
            pop_w - 32.0,
            "Touchpad Gain",
            &format!("{:.2}x", scroll.params.touchpad_gain),
            t_norm,
            UiAction::SliderTouchpadGain,
            ui,
            palette,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_slider_row(
        &self,
        x: f32,
        y: f32,
        w: f32,
        label: &str,
        value_text: &str,
        norm: f32,
        action: UiAction,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
    ) {
        self.draw_text(
            label,
            D2D_RECT_F { left: x, top: y, right: x + w * 0.65, bottom: y + 18.0 },
            &self.font_small,
            palette.text_secondary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );
        self.draw_text(
            value_text,
            D2D_RECT_F { left: x + w * 0.5, top: y, right: x + w, bottom: y + 18.0 },
            &self.font_small,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );

        let track_y = y + 27.0;
        let hit_rect = D2D_RECT_F { left: x, top: y + 16.0, right: x + w, bottom: y + 38.0 };
        ui.hit_targets.push(UiHitTarget { rect: hit_rect, action });

        self.set_color(palette.bar_border);
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x, top: track_y - 2.0, right: x + w, bottom: track_y + 2.0 },
                radiusX: 2.0,
                radiusY: 2.0,
            },
            &self.brush,
        );

        let knob_x = x + norm.clamp(0.0, 1.0) * w;
        self.set_color(palette.accent);
        self.ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: track_y - 2.0,
                    right: knob_x.max(x + 2.0),
                    bottom: track_y + 2.0,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            },
            &self.brush,
        );

        self.ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: knob_x, y: track_y },
                radiusX: 6.0,
                radiusY: 6.0,
            },
            &self.brush,
        );
    }

    unsafe fn draw_welcome(
        &self,
        p3: &Phase3UiView,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        sidebar_w: f32,
        view_w: f32,
        view_h: f32,
        top_h: f32,
    ) {
        if p3.recent_files.is_empty() {
            ui.home_max_scroll_y = 0.0;
            ui.home_scroll_y = 0.0;
            let cx = sidebar_w + (view_w - sidebar_w) * 0.5;
            let cy = top_h + (view_h - top_h) * 0.46;
            let card_w = 436.0f32.min(view_w - sidebar_w - 48.0).max(260.0);
            let card_h = 250.0;
            let card = D2D_RECT_F {
                left: cx - card_w * 0.5,
                top: cy - card_h * 0.5,
                right: cx + card_w * 0.5,
                bottom: cy + card_h * 0.5,
            };

            let rr = D2D1_ROUNDED_RECT { rect: card, radiusX: 12.0, radiusY: 12.0 };
            self.set_color(palette.surface_bg);
            self.ctx.FillRoundedRectangle(&rr, &self.brush);
            self.set_color(palette.surface_border);
            self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

            if let Some(ref bmp) = self.brand_bitmap {
                let s = 48.0;
                let r = D2D_RECT_F {
                    left: cx - s * 0.5,
                    top: card.top + 24.0,
                    right: cx + s * 0.5,
                    bottom: card.top + 24.0 + s,
                };
                self.ctx.DrawBitmap(
                    bmp,
                    Some(&r),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            } else {
                self.draw_doc_hero_icon(cx, card.top + 48.0, palette.accent);
            }

            self.draw_text(
                "AtomPDF",
                D2D_RECT_F { left: card.left, top: card.top + 80.0, right: card.right, bottom: card.top + 114.0 },
                &self.font_hero,
                palette.text_primary,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );

            let sub = ui
                .status_message
                .as_deref()
                .unwrap_or("Drop any PDF here or press Ctrl+O to open");
            self.draw_text(
                sub,
                D2D_RECT_F { left: card.left + 20.0, top: card.top + 118.0, right: card.right - 20.0, bottom: card.top + 142.0 },
                &self.font_ui,
                palette.text_secondary,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );

            let btn_w = 148.0;
            let btn_h = 36.0;
            let btn = D2D_RECT_F {
                left: cx - btn_w * 0.5,
                top: card.top + 158.0,
                right: cx + btn_w * 0.5,
                bottom: card.top + 158.0 + btn_h,
            };
            ui.hit_targets.push(UiHitTarget { rect: btn, action: UiAction::OpenFile });
            let hovered = ui.hovered_action == Some(UiAction::OpenFile);
            self.set_color(if hovered {
                Rgba {
                    r: (palette.accent.r * 0.88).clamp(0.0, 1.0),
                    g: (palette.accent.g * 0.88).clamp(0.0, 1.0),
                    b: (palette.accent.b * 0.88).clamp(0.0, 1.0),
                    a: 1.0,
                }
            } else {
                palette.accent
            });
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: btn, radiusX: 8.0, radiusY: 8.0 },
                &self.brush,
            );
            self.draw_text(
                "Open PDF",
                btn,
                &self.font_ui_bold,
                Rgba::hex(0xFFFFFF, 1.0),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );

            self.draw_text(
                "Ctrl+F Find  •  F12 Contents  •  Ctrl+Tab Switch Tab  •  F11 Zen",
                D2D_RECT_F { left: card.left + 12.0, top: card.bottom - 34.0, right: card.right - 12.0, bottom: card.bottom - 12.0 },
                &self.font_small,
                palette.text_secondary,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            return;
        }

        // Sumatra-inspired Recently Opened Grid
        let area = D2D_RECT_F {
            left: sidebar_w,
            top: top_h,
            right: view_w,
            bottom: view_h,
        };
        ui.home_rect = Some(area);
        self.ctx.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        let pad_x = 38.0f32;
        let avail_w = (view_w - sidebar_w - pad_x * 2.0).max(240.0);
        let max_content_w = 1120.0f32;
        let content_w = avail_w.min(max_content_w);
        let origin_x = sidebar_w + ((view_w - sidebar_w) - content_w) * 0.5;
        let scroll_y = ui.home_scroll_y;

        // Header row: "Recently Opened" + [Folder] "Open a document..."
        let hdr_y = top_h + 24.0 - scroll_y;
        self.draw_text(
            "Recently Opened",
            D2D_RECT_F {
                left: origin_x,
                top: hdr_y,
                right: origin_x + 190.0,
                bottom: hdr_y + 30.0,
            },
            &self.font_hero,
            palette.text_primary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        let open_link_r = D2D_RECT_F {
            left: origin_x + 190.0,
            top: hdr_y + 2.0,
            right: origin_x + 346.0,
            bottom: hdr_y + 28.0,
        };
        ui.hit_targets.push(UiHitTarget { rect: open_link_r, action: UiAction::OpenFile });
        let open_hover = ui.hovered_action == Some(UiAction::OpenFile);
        if open_hover {
            self.set_color(palette.icon_hover_bg);
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: open_link_r, radiusX: 6.0, radiusY: 6.0 },
                &self.brush,
            );
        }
        let link_col = if open_hover { palette.accent } else { palette.text_secondary };
        self.draw_folder_icon(
            D2D_RECT_F {
                left: open_link_r.left + 4.0,
                top: open_link_r.top + 3.0,
                right: open_link_r.left + 24.0,
                bottom: open_link_r.bottom - 3.0,
            },
            link_col,
        );
        self.draw_text(
            "Open a document...",
            D2D_RECT_F {
                left: open_link_r.left + 27.0,
                top: open_link_r.top,
                right: open_link_r.right - 4.0,
                bottom: open_link_r.bottom,
            },
            &self.font_ui,
            link_col,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        // Grid metrics (2..=5 columns depending on viewport width)
        let gap_x = 20.0f32;
        let gap_y = 22.0f32;
        let cols = (((content_w + gap_x) / 210.0).floor() as usize).clamp(2, 5);
        let card_w = ((content_w - gap_x * (cols as f32 - 1.0)) / cols as f32).floor();
        let thumb_h = (card_w * 0.66).round().clamp(92.0, 156.0);
        let label_h = 26.0;
        let card_h = thumb_h + label_h;
        let grid_top = hdr_y + 48.0;

        let mut hovered_tooltip: Option<(D2D_RECT_F, String)> = None;

        for (idx, path) in p3.recent_files.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let cx = origin_x + col as f32 * (card_w + gap_x);
            let cy = grid_top + row as f32 * (card_h + gap_y);
            if cy + card_h < top_h - 10.0 || cy > view_h + 10.0 {
                continue;
            }

            let card_r = D2D_RECT_F {
                left: cx,
                top: cy,
                right: cx + card_w,
                bottom: cy + card_h,
            };
            let action = UiAction::OpenRecent(idx);
            ui.hit_targets.push(UiHitTarget { rect: card_r, action });
            let is_hover = ui.hovered_action == Some(action);
            let is_press = ui.pressed_action == Some(action);

            let thumb_r = D2D_RECT_F {
                left: cx,
                top: cy,
                right: cx + card_w,
                bottom: cy + thumb_h,
            };
            let thumb_rr = D2D1_ROUNDED_RECT { rect: thumb_r, radiusX: 6.0, radiusY: 6.0 };

            // Card thumbnail backdrop
            let card_bg = if is_press {
                palette.icon_active_bg
            } else if is_hover {
                palette.surface_bg
            } else {
                Rgba { a: 0.72, ..palette.surface_bg }
            };
            self.set_color(card_bg);
            self.ctx.FillRoundedRectangle(&thumb_rr, &self.brush);

            let key = path.to_string_lossy().to_lowercase();
            if let Some(Some(bmp)) = self.recent_thumbs.get(&key) {
                let sz = bmp.GetSize();
                let pad = 6.0;
                let max_bw = (card_w - pad * 2.0).max(16.0);
                let max_bh = (thumb_h - pad * 2.0).max(16.0);
                let scale = (max_bw / sz.width.max(1.0)).min(max_bh / sz.height.max(1.0));
                let dw = sz.width * scale;
                let dh = sz.height * scale;
                let dx = cx + (card_w - dw) * 0.5;
                let dy = cy + (thumb_h - dh) * 0.5;
                let dst = D2D_RECT_F { left: dx, top: dy, right: dx + dw, bottom: dy + dh };
                self.ctx.DrawBitmap(
                    bmp,
                    Some(&dst),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            } else {
                // Clean paper skeleton placeholder while thumbnail renders async
                let pw = (thumb_h - 18.0) * 0.72;
                let ph = thumb_h - 18.0;
                let pr = D2D_RECT_F {
                    left: cx + (card_w - pw) * 0.5,
                    top: cy + 9.0,
                    right: cx + (card_w + pw) * 0.5,
                    bottom: cy + 9.0 + ph,
                };
                self.set_color(Rgba::hex(0xFFFFFF, 0.12));
                self.ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: pr, radiusX: 3.0, radiusY: 3.0 },
                    &self.brush,
                );
                self.set_color(palette.surface_border);
                self.ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: pr, radiusX: 3.0, radiusY: 3.0 },
                    &self.brush,
                    1.0,
                    None,
                );
            }

            // Card border (accent on hover or active context menu target)
            let is_menu_target = ui.recent_menu.is_some_and(|m| m.index == idx);
            let is_pinned = p3.pinned_files.iter().any(|k| k == &key);
            self.set_color(if is_hover || is_menu_target {
                palette.accent
            } else {
                palette.surface_border
            });
            self.ctx.DrawRoundedRectangle(
                &thumb_rr,
                &self.brush,
                if is_hover || is_menu_target { 1.4 } else { 1.0 },
                None,
            );

            // Subtle pinned indicator badge in the top-right corner of the thumbnail
            if is_pinned {
                let badge = D2D_RECT_F {
                    left: thumb_r.right - 26.0,
                    top: thumb_r.top + 6.0,
                    right: thumb_r.right - 6.0,
                    bottom: thumb_r.top + 26.0,
                };
                let badge_rr = D2D1_ROUNDED_RECT { rect: badge, radiusX: 6.0, radiusY: 6.0 };
                self.set_color(Rgba { a: 0.90, ..palette.surface_bg });
                self.ctx.FillRoundedRectangle(&badge_rr, &self.brush);
                self.set_color(palette.surface_border);
                self.ctx.DrawRoundedRectangle(&badge_rr, &self.brush, 1.0, None);
                self.draw_note_pin_icon(
                    D2D_RECT_F {
                        left: badge.left + 3.0,
                        top: badge.top + 3.0,
                        right: badge.right - 3.0,
                        bottom: badge.bottom - 3.0,
                    },
                    palette.accent,
                );
            }

            // Footer: tiny vector doc icon + truncated filename
            let lbl_top = cy + thumb_h + 4.0;
            let icon_r = D2D_RECT_F {
                left: cx + 2.0,
                top: lbl_top + 3.0,
                right: cx + 16.0,
                bottom: lbl_top + 17.0,
            };
            self.draw_doc_mini_icon(
                icon_r,
                if is_hover || is_menu_target { palette.accent } else { palette.text_muted },
            );

            let fname = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let max_chars = ((card_w - 22.0) / 6.6).floor().max(8.0) as usize;
            let short_name = truncate_ellipsis(&fname, max_chars);
            self.draw_text(
                &short_name,
                D2D_RECT_F {
                    left: cx + 20.0,
                    top: lbl_top,
                    right: cx + card_w - 2.0,
                    bottom: lbl_top + 22.0,
                },
                &self.font_small,
                if is_hover || is_menu_target { palette.text_primary } else { palette.text_secondary },
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );

            if is_hover && ui.recent_menu.is_none() {
                hovered_tooltip = Some((card_r, path.to_string_lossy().into_owned()));
            }
        }

        let total_rows = (p3.recent_files.len() + cols - 1) / cols;
        let total_content_h = 24.0 + 48.0 + total_rows as f32 * (card_h + gap_y) + 24.0;
        ui.home_max_scroll_y = (total_content_h - (view_h - top_h)).max(0.0);

        // Full path tooltip on hovered card (Sumatra-style, safely clamped inside viewport)
        if let Some((cr, full_path)) = hovered_tooltip {
            let max_tip_w = (view_w - sidebar_w - 24.0).max(200.0);
            let tip_w = ((full_path.chars().count() as f32 * 7.1) + 24.0).clamp(160.0, max_tip_w);
            let tip_h = 26.0;
            let tx = (cr.left + (cr.right - cr.left - tip_w) * 0.5)
                .clamp(sidebar_w + 12.0, (view_w - tip_w - 12.0).max(sidebar_w + 12.0));
            let ty = if cr.bottom + tip_h + 8.0 <= view_h {
                cr.bottom + 4.0
            } else {
                (cr.top - tip_h - 4.0).max(top_h + 6.0)
            };
            let tip_r = D2D_RECT_F { left: tx, top: ty, right: tx + tip_w, bottom: ty + tip_h };
            self.set_color(palette.surface_bg);
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: tip_r, radiusX: 6.0, radiusY: 6.0 },
                &self.brush,
            );
            self.set_color(palette.surface_border);
            self.ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: tip_r, radiusX: 6.0, radiusY: 6.0 },
                &self.brush,
                1.0,
                None,
            );
            let max_tip_chars = ((tip_w - 20.0) / 7.0).floor().max(16.0) as usize;
            let tip_text = truncate_ellipsis(&full_path, max_tip_chars);
            self.ctx.PushAxisAlignedClip(&tip_r, D2D1_ANTIALIAS_MODE_ALIASED);
            self.draw_text(
                &tip_text,
                D2D_RECT_F { left: tip_r.left + 10.0, top: tip_r.top, right: tip_r.right - 10.0, bottom: tip_r.bottom },
                &self.font_small,
                palette.text_primary,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            self.ctx.PopAxisAlignedClip();
        }

        self.ctx.PopAxisAlignedClip();
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_recent_context_menu(
        &self,
        menu: RecentContextMenu,
        p3: &Phase3UiView,
        ui: &mut UiFrameState,
        palette: &ThemePalette,
        view_w: f32,
        view_h: f32,
        top_h: f32,
    ) {
        let Some(path) = p3.recent_files.get(menu.index) else {
            return;
        };
        let key = path.to_string_lossy().to_lowercase();
        let is_pinned = p3.pinned_files.iter().any(|k| k == &key);

        let menu_w = 204.0f32;
        let pad_y = 6.0f32;
        let item_h = 30.0f32;
        let div_h = 9.0f32;
        let menu_h = pad_y * 2.0 + item_h * 4.0 + div_h;

        let x = if menu.x + menu_w + 8.0 <= view_w {
            menu.x
        } else {
            (menu.x - menu_w).max(8.0)
        }
        .clamp(8.0, (view_w - menu_w - 8.0).max(8.0));
        let y = if menu.y + menu_h + 8.0 <= view_h {
            menu.y
        } else {
            (menu.y - menu_h).max(top_h + 6.0)
        }
        .clamp(top_h + 6.0, (view_h - menu_h - 8.0).max(top_h + 6.0));

        let rect = D2D_RECT_F { left: x, top: y, right: x + menu_w, bottom: y + menu_h };
        ui.recent_menu_rect = Some(rect);

        // Soft layered elevation shadow (offset + low opacity)
        for (spread, dy, alpha) in [(6.0f32, 6.0f32, 0.14f32), (2.5f32, 2.5f32, 0.12f32)] {
            let sr = D2D_RECT_F {
                left: rect.left - spread * 0.5,
                top: rect.top + dy - spread * 0.25,
                right: rect.right + spread * 0.5,
                bottom: rect.bottom + dy + spread * 0.5,
            };
            self.set_color(Rgba::hex(0x000000, alpha));
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: sr, radiusX: 10.0, radiusY: 10.0 },
                &self.brush,
            );
        }

        let rr = D2D1_ROUNDED_RECT { rect, radiusX: 8.0, radiusY: 8.0 };
        self.set_color(palette.surface_bg);
        self.ctx.FillRoundedRectangle(&rr, &self.brush);
        self.set_color(palette.surface_border);
        self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);

        let items: [(UiAction, &str, bool); 4] = [
            (UiAction::RecentMenuOpen(menu.index), "Open Document", false),
            (UiAction::RecentMenuShowInFolder(menu.index), "Show in Folder", false),
            (
                UiAction::RecentMenuTogglePin(menu.index),
                if is_pinned { "Unpin Document" } else { "Pin Document" },
                false,
            ),
            (UiAction::RecentMenuRemove(menu.index), "Remove From History", true),
        ];

        let mut cy = rect.top + pad_y;
        for (i, (action, label, destructive)) in items.iter().enumerate() {
            if i == 3 {
                let line_y = cy + div_h * 0.5;
                self.set_color(palette.surface_border);
                self.ctx.DrawLine(
                    D2D_POINT_2F { x: rect.left + 10.0, y: line_y },
                    D2D_POINT_2F { x: rect.right - 10.0, y: line_y },
                    &self.brush,
                    1.0,
                    None,
                );
                cy += div_h;
            }

            let row_r = D2D_RECT_F {
                left: rect.left + 5.0,
                top: cy,
                right: rect.right - 5.0,
                bottom: cy + item_h,
            };
            ui.hit_targets.push(UiHitTarget { rect: row_r, action: *action });
            let is_hover = ui.hovered_action == Some(*action);
            if is_hover {
                self.set_color(if *destructive {
                    Rgba::hex(0xEF4444, 0.14)
                } else {
                    palette.icon_hover_bg
                });
                self.ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: row_r, radiusX: 5.0, radiusY: 5.0 },
                    &self.brush,
                );
            }

            let danger_col = if ui.theme_mode.is_dark() {
                Rgba::hex(0xF87171, 1.0)
            } else {
                Rgba::hex(0xDC2626, 1.0)
            };
            let fg = if *destructive && is_hover {
                danger_col
            } else {
                palette.text_primary
            };
            let icon_col = if *destructive && is_hover {
                danger_col
            } else if i == 2 && is_pinned {
                palette.accent
            } else if is_hover {
                palette.accent
            } else {
                palette.text_secondary
            };

            let icon_r = D2D_RECT_F {
                left: row_r.left + 8.0,
                top: row_r.top + 7.0,
                right: row_r.left + 24.0,
                bottom: row_r.top + 23.0,
            };
            match i {
                0 => self.draw_doc_mini_icon(icon_r, icon_col),
                1 => self.draw_folder_icon(icon_r, icon_col),
                2 => self.draw_note_pin_icon(icon_r, icon_col),
                _ => self.draw_trash_icon(icon_r, icon_col),
            }

            self.draw_text(
                label,
                D2D_RECT_F {
                    left: row_r.left + 32.0,
                    top: row_r.top,
                    right: row_r.right - 8.0,
                    bottom: row_r.bottom,
                },
                &self.font_ui,
                fg,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            );
            cy += item_h;
        }
    }

    // --- Wonder Icons Vector Primitives (`aquila-lab/wonder-icons`, 16x16 ID2D1PathGeometry) ---

    unsafe fn draw_wonder_icon(&self, icon: WonderIcon, r: D2D_RECT_F, size: f32, color: Rgba) {
        let Some(geo) = self.wonder_icons.get(icon) else {
            return;
        };
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5;
        let s = size / 16.0;
        let ox = cx - size * 0.5;
        let oy = cy - size * 0.5;
        let mut prev = Matrix3x2::default();
        self.ctx.GetTransform(&mut prev);
        self.ctx.SetTransform(&Matrix3x2 {
            M11: s,
            M12: 0.0,
            M21: 0.0,
            M22: s,
            M31: ox,
            M32: oy,
        });
        self.set_color(color);
        self.ctx.FillGeometry(geo, &self.brush, None);
        self.ctx.SetTransform(&prev);
    }

    unsafe fn draw_home_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Grid, r, 15.0, color);
    }

    unsafe fn draw_doc_mini_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::File, r, 13.0, color);
    }

    unsafe fn draw_sidebar_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Sidebar, r, 15.5, color);
    }

    unsafe fn draw_search_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Search, r, 15.0, color);
    }

    unsafe fn draw_chevron_icon(&self, r: D2D_RECT_F, color: Rgba, up: bool) {
        self.draw_wonder_icon(
            if up { WonderIcon::ChevronUp } else { WonderIcon::ChevronDown },
            r,
            14.0,
            color,
        );
    }

    unsafe fn draw_chevron_horiz_icon(&self, r: D2D_RECT_F, color: Rgba, right: bool) {
        self.draw_wonder_icon(
            if right { WonderIcon::ChevronRight } else { WonderIcon::ChevronLeft },
            r,
            14.0,
            color,
        );
    }

    unsafe fn draw_close_icon(&self, r: D2D_RECT_F, color: Rgba, half: f32) {
        let size = (half * 3.8).clamp(11.0, 16.0);
        self.draw_wonder_icon(WonderIcon::Close, r, size, color);
    }

    unsafe fn draw_folder_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Folder, r, 15.5, color);
    }

    unsafe fn draw_sliders_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Adjust, r, 15.5, color);
    }

    unsafe fn draw_plus_icon_sized(&self, r: D2D_RECT_F, color: Rgba, half: f32) {
        let size = (half * 3.4).clamp(12.0, 16.0);
        self.draw_wonder_icon(WonderIcon::Plus, r, size, color);
    }

    unsafe fn draw_tab_doc_icon(&self, cx: f32, cy: f32, color: Rgba) {
        let r = D2D_RECT_F { left: cx - 6.5, top: cy - 6.5, right: cx + 6.5, bottom: cy + 6.5 };
        self.draw_wonder_icon(WonderIcon::File, r, 13.0, color);
    }

    unsafe fn draw_save_icon(&self, r: D2D_RECT_F, color: Rgba) {
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5;
        let l = cx - 5.6;
        let t = cy - 5.6;
        let ri = cx + 5.6;
        let b = cy + 5.6;
        let cut = 3.0;
        self.set_color(color);

        // Outer floppy disk contour with chamfered top-right corner
        if let Ok(geo) = self.d2d_factory.CreatePathGeometry() {
            if let Ok(sink) = geo.Open() {
                sink.BeginFigure(D2D_POINT_2F { x: l + 1.2, y: t }, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddLine(D2D_POINT_2F { x: ri - cut, y: t });
                sink.AddLine(D2D_POINT_2F { x: ri, y: t + cut });
                sink.AddLine(D2D_POINT_2F { x: ri, y: b - 1.2 });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: ri - 1.2, y: b },
                    size: D2D_SIZE_F { width: 1.2, height: 1.2 },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F { x: l + 1.2, y: b });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: l, y: b - 1.2 },
                    size: D2D_SIZE_F { width: 1.2, height: 1.2 },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F { x: l, y: t + 1.2 });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: l + 1.2, y: t },
                    size: D2D_SIZE_F { width: 1.2, height: 1.2 },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                let _ = sink.Close();
                self.ctx.DrawGeometry(&geo, &self.brush, 1.3, None);
            }
        }
        // Top shutter slot
        self.ctx.DrawRectangle(
            &D2D_RECT_F { left: l + 2.4, top: t, right: ri - 3.6, bottom: t + 3.4 },
            &self.brush,
            1.15,
            None,
        );
        // Bottom label window
        self.ctx.DrawRectangle(
            &D2D_RECT_F { left: l + 2.4, top: b - 4.2, right: ri - 2.4, bottom: b },
            &self.brush,
            1.15,
            None,
        );
    }

    unsafe fn draw_print_icon(&self, r: D2D_RECT_F, color: Rgba) {
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5;
        self.set_color(color);
        // Top paper feed tray
        let top_tray = D2D_RECT_F {
            left: cx - 3.6,
            top: cy - 6.0,
            right: cx + 3.6,
            bottom: cy - 2.4,
        };
        self.ctx.DrawRectangle(&top_tray, &self.brush, 1.3, None);
        // Printer body
        let body = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cx - 6.2,
                top: cy - 2.4,
                right: cx + 6.2,
                bottom: cy + 3.2,
            },
            radiusX: 1.8,
            radiusY: 1.8,
        };
        self.ctx.DrawRoundedRectangle(&body, &self.brush, 1.3, None);
        // Bottom output paper sheet
        let out_paper = D2D_RECT_F {
            left: cx - 3.6,
            top: cy + 0.8,
            right: cx + 3.6,
            bottom: cy + 6.0,
        };
        self.ctx.DrawRectangle(&out_paper, &self.brush, 1.3, None);
    }

    unsafe fn draw_note_pin_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::ChatText, r, 15.0, color);
    }

    unsafe fn draw_copy_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Copy, r, 14.5, color);
    }

    unsafe fn draw_trash_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Trash, r, 14.5, color);
    }

    unsafe fn draw_win_min_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Minus, r, 13.0, color);
    }

    unsafe fn draw_win_max_icon(&self, r: D2D_RECT_F, color: Rgba, maximized: bool) {
        self.draw_wonder_icon(
            if maximized { WonderIcon::Copy } else { WonderIcon::Square },
            r,
            13.5,
            color,
        );
    }

    unsafe fn draw_minus_icon(&self, r: D2D_RECT_F, color: Rgba) {
        self.draw_wonder_icon(WonderIcon::Minus, r, 13.0, color);
    }

    unsafe fn draw_doc_hero_icon(&self, cx: f32, cy: f32, color: Rgba) {
        let r = D2D_RECT_F { left: cx - 18.0, top: cy - 18.0, right: cx + 18.0, bottom: cy + 18.0 };
        self.draw_wonder_icon(WonderIcon::File, r, 34.0, color);
    }

    unsafe fn draw_text(
        &self,
        text: &str,
        rect: D2D_RECT_F,
        fmt: &IDWriteTextFormat,
        color: Rgba,
        align: DWRITE_TEXT_ALIGNMENT,
    ) {
        let _ = fmt.SetTextAlignment(align);
        let wide: Vec<u16> = text.encode_utf16().collect();
        self.set_color(color);
        self.ctx.DrawText(
            &wide,
            fmt,
            &rect,
            &self.brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    #[inline]
    unsafe fn set_color(&self, c: Rgba) {
        self.brush.SetColor(&c.to_d2d());
    }
}

fn create_text_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
) -> Result<IDWriteTextFormat, String> {
    let fam: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    let loc: Vec<u16> = "en-US".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                PCWSTR(fam.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                PCWSTR(loc.as_ptr()),
            )
            .map_err(|e| format!("CreateTextFormat: {e}"))?;
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        Ok(fmt)
    }
}

fn create_wrapped_text_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
) -> Result<IDWriteTextFormat, String> {
    let fam: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    let loc: Vec<u16> = "en-US".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                PCWSTR(fam.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                PCWSTR(loc.as_ptr()),
            )
            .map_err(|e| format!("CreateTextFormat(wrap): {e}"))?;
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        Ok(fmt)
    }
}

fn truncate_ellipsis(s: &str, max_chars: usize) -> String {
    let cnt = s.chars().count();
    if cnt <= max_chars || max_chars <= 3 {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Quantizes continuous zoom*dpi into ~6% buckets rounded UP so rendered text is never
/// upscaled with blurry bilinear stretching.
fn quantize_scale_milli(scale: f32) -> u32 {
    let clamped = scale.clamp(0.25, 16.0);
    let step = (clamped.ln() / 1.06_f32.ln()).ceil();
    let quantized = 1.06_f32.powf(step);
    (quantized * 1000.0).round().max(250.0) as u32
}
