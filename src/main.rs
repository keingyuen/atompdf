//! AtomPDF — Ultra-lightweight native Windows PDF reader with 120Hz GPU smooth scrolling.
//!
//! Phase 2: Multi-tab Sumatra-style chrome, single-pass HiDPI + N±1 crisp prefetch,
//! smoothly animated Outline/Contents sidebar (F12), inline Ctrl+F search with match
//! highlights, and persistent per-file reading positions & physics preferences.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod direct_manip;
mod epub;
mod pdf_engine;
mod pdfium_ffi;
mod renderer;
mod scroll_physics;
mod session;
mod theme;
mod wonder_icons;

use crate::direct_manip::{DirectManipController, WM_APP_DM_WAKEUP};
use crate::pdf_engine::{
    AnnotCommand, DocumentMeta, PageLayoutMode, PdfEvent, PdfWorker, PrintRequest, RenderedTile,
    WM_APP_PDF_EVENT,
};
use crate::pdfium_ffi::{AnnotSubtype, PdfLinkTarget, SearchMatch, TextSelectionInfo};
use crate::renderer::{
    Phase3UiView, PopoverUiView, RecentContextMenu, Renderer, SearchUiView, SidebarTab, TabLabel,
    ToastKind, UiAction, UiFrameState,
};
use crate::scroll_physics::{ScrollEngine, ScrollPreset};
use crate::session::{normalize_path_key, FileBookmark, SavedSession};
use crate::theme::{CANVAS_MARGIN_X, HIGHLIGHT_SWATCHES, SIDEBAR_WIDTH, TOP_BAR_HEIGHT};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::PathBuf;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GlobalFree, BOOL, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmGetCompositionTimingInfo, DwmSetWindowAttribute,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWM_TIMING_INFO,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
    COPYDATASTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, SetProcessWorkingSetSizeEx, GMEM_MOVEABLE,
    SETPROCESSWORKINGSETSIZEEX_FLAGS,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{GetCurrentProcess, WaitForSingleObject};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F11, VK_F12, VK_F3, VK_F5, VK_HOME, VK_LEFT, VK_NEXT, VK_OEM_COMMA,
    VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, FileOpenDialog, IFileOpenDialog,
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, HDROP, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetClientRect, GetCursorPos,
    GetWindowLongW, GetWindowPlacement, IsIconic, IsZoomed, LoadCursorW, LoadImageW,
    MsgWaitForMultipleObjectsEx, PeekMessageW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetCursor, SetForegroundWindow, SetWindowLongW, SetWindowPlacement, SetWindowPos,
    SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage, WaitMessage, CS_DBLCLKS,
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWL_STYLE, HICON, HTCAPTION, HTCLIENT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM,
    IDC_SIZEALL, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED, MSG, MWMO_INPUTAVAILABLE,
    NCCALCSIZE_PARAMS, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, SIZE_MINIMIZED, SM_CXICON,
    SM_CXPADDEDBORDER, SM_CXSMICON, SM_CYFRAME, SM_CYICON, SM_CYSMICON, SPI_GETCLIENTAREAANIMATION,
    SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOWPLACEMENT,
    WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES,
    WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE,
    WM_NCHITTEST, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS,
    WM_SETICON, WM_SIZE, WM_SYSKEYDOWN, WNDCLASSEXW,
    WS_EX_ACCEPTFILES, WS_OVERLAPPEDWINDOW,
};

const DM_POINTERHITTEST: u32 = 0x0250;
const CF_UNICODETEXT: u32 = 13;
const ATOMPDF_COPYDATA_OPEN_PDF: usize = 0x4154_4F4D; // "ATOM"

thread_local! {
    static APP_STATE: RefCell<Option<Box<AppState>>> = const { RefCell::new(None) };
}

struct Clock {
    inv_freq: f64,
    start_ticks: i64,
}

impl Clock {
    fn new() -> Self {
        let mut freq = 1i64;
        let mut start = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut freq);
            let _ = QueryPerformanceCounter(&mut start);
        }
        Self {
            inv_freq: 1.0 / (freq.max(1) as f64),
            start_ticks: start,
        }
    }

    fn now_s(&self) -> f64 {
        let mut cur = 0i64;
        unsafe {
            let _ = QueryPerformanceCounter(&mut cur);
        }
        (cur - self.start_ticks) as f64 * self.inv_freq
    }

    fn query_refresh_period_s(&self) -> f64 {
        unsafe {
            let mut info = DWM_TIMING_INFO {
                cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
                ..Default::default()
            };
            if DwmGetCompositionTimingInfo(None, &mut info).is_ok() {
                if info.qpcRefreshPeriod > 0 {
                    let s = info.qpcRefreshPeriod as f64 * self.inv_freq;
                    if (1.0 / 360.0..=1.0 / 30.0).contains(&s) {
                        return s;
                    }
                }
                if info.rateRefresh.uiNumerator > 0 && info.rateRefresh.uiDenominator > 0 {
                    let s = info.rateRefresh.uiDenominator as f64
                        / info.rateRefresh.uiNumerator as f64;
                    if (1.0 / 360.0..=1.0 / 30.0).contains(&s) {
                        return s;
                    }
                }
            }
        }
        1.0 / 120.0
    }
}

struct NotePopoverState {
    page_index: usize,
    annot_index: usize,
    subtype: AnnotSubtype,
    color_rgb: u32,
    text: String,
    initial_text: String,
}

#[derive(Debug, Clone, Copy)]
struct SelectionDrag {
    page_index: usize,
    start_dips: (f32, f32),
    start_norm: (f32, f32),
    active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseConfirmTarget {
    Tab(usize),
    AppExit,
}

#[derive(Debug, Clone, Copy)]
enum WinCmd {
    Minimize,
    ToggleMaximize,
}

struct TabState {
    doc_id: u64,
    path: PathBuf,
    title: String,
    doc: Option<DocumentMeta>,
    open_requested: bool,
    dirty: bool,
    saving: bool,
    annot_scan_requested: bool,
    /// Saved viewport state when tab is inactive
    saved_x: f64,
    saved_y: f64,
    saved_zoom: f64,
    pre_fit_zoom: Option<f64>,
    sidebar_scroll_y: f32,
    /// Per-tab Ctrl+F search state
    search_open: bool,
    search_query: String,
    search_matches: Vec<SearchMatch>,
    search_active: usize,
    search_gen: u64,
    searching: bool,
    /// Per-tab Phase 3 text selection & inline note popover state
    selection: Option<TextSelectionInfo>,
    sel_gen: u64,
    popover: Option<NotePopoverState>,
    /// Per-tab navigation jump history (Alt+Left / Alt+Right)
    nav_back: Vec<f64>,
    nav_forward: Vec<f64>,
    /// Preserved `(scroll_y, zoom)` when reloading via F5 / Ctrl+R
    reload_restore: Option<(f64, f64)>,
}

impl TabState {
    fn new(doc_id: u64, path: PathBuf, open_requested: bool) -> Self {
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.pdf".to_string());
        Self {
            doc_id,
            path,
            title,
            doc: None,
            open_requested,
            dirty: false,
            saving: false,
            annot_scan_requested: false,
            saved_x: 0.0,
            saved_y: 0.0,
            saved_zoom: 1.0,
            pre_fit_zoom: None,
            sidebar_scroll_y: 0.0,
            search_open: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_active: 0,
            search_gen: 0,
            searching: false,
            selection: None,
            sel_gen: 0,
            popover: None,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            reload_restore: None,
        }
    }
}

struct AppState {
    hwnd: HWND,
    clock: Clock,
    renderer: Renderer,
    pdf_worker: PdfWorker,
    direct_manip: Option<DirectManipController>,
    scroll: ScrollEngine,
    ui: UiFrameState,
    session: SavedSession,

    tabs: Vec<TabState>,
    active_tab: usize,
    closed_tabs: Vec<PathBuf>,
    layout_mode: PageLayoutMode,
    home_open: bool,
    requested_thumbs: std::collections::HashSet<String>,

    needs_redraw: bool,
    plan_dirty: bool,
    force_plan_refresh: bool,
    last_plan_sig: Option<(u64, usize, usize, u32, bool, i32, i32)>,
    pending_tiles: VecDeque<RenderedTile>,
    refresh_period_s: f64,
    last_activity_s: f64,
    last_frame_s: f64,
    toast_until_s: f64,
    was_idle: bool,
    high_surrogate: Option<u16>,

    /// Interaction states
    space_held: bool,
    active_slider: Option<UiAction>,
    scrollbar_drag_offset: f32,
    sel_drag: Option<SelectionDrag>,
    last_highlight_idx: usize,
    pending_close_confirm: Option<CloseConfirmTarget>,
    close_after_save: Option<CloseConfirmTarget>,
    saved_placement: WINDOWPLACEMENT,
    saved_style: i32,
    cursor_dips: (f32, f32),
    quit_requested: bool,

    /// Deferred Win32 actions executed outside `APP_STATE.borrow_mut()` to prevent re-entrancy
    pending_open_dialog: bool,
    pending_print_dialog: bool,
    pending_window_title: Option<String>,
    pending_zen_toggle: bool,
    pending_win_cmd: Option<WinCmd>,
}

impl AppState {
    fn active_tab_ref(&self) -> Option<&TabState> {
        self.tabs.get(self.active_tab)
    }

    fn active_tab_mut(&mut self) -> Option<&mut TabState> {
        self.tabs.get_mut(self.active_tab)
    }

    fn ensure_recent_thumbnails(&mut self) {
        for path in self.session.recent_files.iter().take(25) {
            let key = normalize_path_key(path);
            if !self.renderer.has_thumbnail(&key) && self.requested_thumbs.insert(key) {
                self.pdf_worker.request_thumbnail(path.clone());
            }
        }
    }

    fn active_doc(&self) -> Option<&DocumentMeta> {
        self.active_tab_ref().and_then(|t| t.doc.as_ref())
    }

    fn is_popover_focused(&self) -> bool {
        self.active_tab_ref()
            .is_some_and(|t| t.popover.is_some() && t.doc.is_some())
    }

    fn is_search_focused(&self) -> bool {
        !self.is_popover_focused()
            && self
                .active_tab_ref()
                .is_some_and(|t| t.search_open && t.doc.is_some())
    }

    fn show_toast(&mut self, msg: impl Into<String>, kind: ToastKind, duration_s: f64) {
        let now = self.clock.now_s();
        self.ui.toast_message = Some((msg.into(), kind));
        self.ui.toast_alpha = 1.0;
        self.toast_until_s = now + duration_s;
        self.needs_redraw = true;
    }

    fn commit_popover(&mut self, close: bool) {
        let mut update_cmd: Option<AnnotCommand> = None;
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if let Some(ref mut pop) = tab.popover {
                if pop.text != pop.initial_text {
                    pop.initial_text = pop.text.clone();
                    if let Some(ref mut doc) = tab.doc {
                        if let Some(a) = doc
                            .annotations
                            .iter_mut()
                            .find(|a| a.page_index == pop.page_index && a.annot_index == pop.annot_index)
                        {
                            a.contents = pop.text.clone();
                        }
                    }
                    update_cmd = Some(AnnotCommand::Update {
                        doc_id: tab.doc_id,
                        page_index: pop.page_index,
                        annot_index: pop.annot_index,
                        color_rgb: None,
                        contents: Some(pop.text.clone()),
                    });
                }
            }
            if close {
                tab.popover = None;
            }
        }
        if let Some(cmd) = update_cmd {
            self.pdf_worker.send_annot_command(cmd);
        }
        self.needs_redraw = true;
    }

    fn open_popover_for(&mut self, page_index: usize, annot_index: usize) {
        self.commit_popover(true);
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            let found = tab.doc.as_ref().and_then(|d| {
                d.annotations
                    .iter()
                    .find(|a| a.page_index == page_index && a.annot_index == annot_index)
                    .cloned()
            });
            if let Some(a) = found {
                tab.selection = None;
                tab.popover = Some(NotePopoverState {
                    page_index: a.page_index,
                    annot_index: a.annot_index,
                    subtype: a.subtype,
                    color_rgb: a.color_rgb,
                    text: a.contents.clone(),
                    initial_text: a.contents,
                });
                self.needs_redraw = true;
            }
        }
    }

    fn highlight_current_selection(&mut self, swatch_idx: usize, open_popover: bool) {
        let idx = swatch_idx.min(HIGHLIGHT_SWATCHES.len() - 1);
        self.last_highlight_idx = idx;
        let color_rgb = HIGHLIGHT_SWATCHES[idx].1;
        let cmd = self.tabs.get_mut(self.active_tab).and_then(|tab| {
            let sel = tab.selection.take()?;
            Some(AnnotCommand::CreateHighlight {
                doc_id: tab.doc_id,
                page_index: sel.page_index,
                quads_pdf: sel.quad_points_pdf,
                bounds_pdf: sel.bounds_pdf,
                color_rgb,
                contents: String::new(),
                open_popover,
            })
        });
        if let Some(c) = cmd {
            self.pdf_worker.send_annot_command(c);
            self.needs_redraw = true;
        }
    }

    fn copy_current_selection(&mut self) {
        let text = self
            .tabs
            .get_mut(self.active_tab)
            .and_then(|t| t.selection.as_ref().map(|s| s.text.clone()));
        if let Some(txt) = text {
            if !txt.is_empty() && write_clipboard_text(self.hwnd, &txt) {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.selection = None;
                }
                self.show_toast("Copied to clipboard", ToastKind::Info, 1.8);
            }
        }
    }

    fn save_tab(&mut self, tab_idx: usize) {
        if tab_idx == self.active_tab {
            self.commit_popover(false);
        }
        let req = self.tabs.get_mut(tab_idx).and_then(|tab| {
            if tab.doc.is_none() || tab.saving {
                return None;
            }
            tab.saving = true;
            Some((tab.doc_id, tab.path.clone(), tab.title.clone()))
        });
        if let Some((doc_id, path, title)) = req {
            self.pdf_worker.save_document(doc_id, path);
            self.show_toast(format!("Saving {title}..."), ToastKind::Info, 2.0);
        }
    }

    fn save_active_tab(&mut self) {
        let idx = self.active_tab;
        self.save_tab(idx);
    }

    fn page_pos_at_dips(&self, mx: f32, my: f32) -> Option<(usize, (f32, f32))> {
        let doc = self.active_doc()?;
        let top_h = if self.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
        let sb_w = self.ui.effective_sidebar_w();
        if my < top_h || mx < sb_w {
            return None;
        }
        let zoom = self.scroll.zoom as f32;
        let y_unscaled = ((my - top_h) + self.scroll.y as f32) / zoom.max(0.05);
        let cand = doc
            .pages
            .partition_point(|p| p.y_offset_dips + p.height_dips < y_unscaled);
        let check_from = cand.saturating_sub(2);
        let check_to = (cand + 3).min(doc.pages.len());
        let rot = doc.rotation_quadrants & 3;
        for p_idx in check_from..check_to {
            let page = &doc.pages[p_idx];
            let pw = page.width_dips * zoom;
            let ph = page.height_dips * zoom;
            let left = sb_w + (CANVAS_MARGIN_X + page.x_offset_dips) * zoom - self.scroll.x as f32;
            let top = top_h + page.y_offset_dips * zoom - self.scroll.y as f32;
            if mx >= left && mx <= left + pw && my >= top && my <= top + ph {
                let vx = ((mx - left) / pw.max(1.0)).clamp(0.0, 1.0);
                let vy = ((my - top) / ph.max(1.0)).clamp(0.0, 1.0);
                let (nx, ny) = match rot {
                    1 => (vy, 1.0 - vx),
                    2 => (1.0 - vx, 1.0 - vy),
                    3 => (1.0 - vy, vx),
                    _ => (vx, vy),
                };
                return Some((p_idx, (nx, ny)));
            }
        }
        None
    }

    fn norm_on_page_at_dips(&self, page_index: usize, mx: f32, my: f32) -> Option<(f32, f32)> {
        let doc = self.active_doc()?;
        let page = doc.pages.get(page_index)?;
        let top_h = if self.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
        let sb_w = self.ui.effective_sidebar_w();
        let zoom = self.scroll.zoom as f32;
        let pw = page.width_dips * zoom;
        let ph = page.height_dips * zoom;
        let left = sb_w + (CANVAS_MARGIN_X + page.x_offset_dips) * zoom - self.scroll.x as f32;
        let top = top_h + page.y_offset_dips * zoom - self.scroll.y as f32;
        let vx = ((mx - left) / pw.max(1.0)).clamp(0.0, 1.0);
        let vy = ((my - top) / ph.max(1.0)).clamp(0.0, 1.0);
        let (nx, ny) = match doc.rotation_quadrants & 3 {
            1 => (vy, 1.0 - vx),
            2 => (1.0 - vx, 1.0 - vy),
            3 => (1.0 - vy, vx),
            _ => (vx, vy),
        };
        Some((nx, ny))
    }

    /// Hit-tests the Drawboard-style circular start/end handles of the active text selection.
    /// Returns `(page_index, fixed_opposite_anchor_norm)` so dragging adjusts the selection smoothly.
    fn hit_test_selection_handle(&self, mx: f32, my: f32) -> Option<(usize, (f32, f32))> {
        let sel = self.active_tab_ref()?.selection.as_ref()?;
        let first = sel.rects.first()?;
        let last = sel.rects.last()?;
        let doc = self.active_doc()?;
        let page = doc.pages.get(sel.page_index)?;
        let top_h = if self.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
        let sb_w = self.ui.effective_sidebar_w();
        let zoom = self.scroll.zoom as f32;
        let pw = page.width_dips * zoom;
        let ph = page.height_dips * zoom;
        let left = sb_w + (CANVAS_MARGIN_X + page.x_offset_dips) * zoom - self.scroll.x as f32;
        let top = top_h + page.y_offset_dips * zoom - self.scroll.y as f32;

        let start_hx = left + first.left * pw;
        let start_hy = top + first.bottom * ph + 5.7;
        if (mx - start_hx).hypot(my - start_hy) <= 10.0 {
            let anchor = (last.right, (last.top + last.bottom) * 0.5);
            return Some((sel.page_index, anchor));
        }

        let end_hx = left + last.right * pw;
        let end_hy = top + last.bottom * ph + 5.7;
        if (mx - end_hx).hypot(my - end_hy) <= 10.0 {
            let anchor = (first.left, (first.top + first.bottom) * 0.5);
            return Some((sel.page_index, anchor));
        }
        None
    }

    fn hit_test_annotation_at(&self, mx: f32, my: f32) -> Option<(usize, usize)> {
        let (p_idx, _) = self.page_pos_at_dips(mx, my)?;
        let doc = self.active_doc()?;
        let page = doc.pages.get(p_idx)?;
        let top_h = if self.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
        let sb_w = self.ui.effective_sidebar_w();
        let zoom = self.scroll.zoom as f32;
        let pw = page.width_dips * zoom;
        let ph = page.height_dips * zoom;
        let left = sb_w + (CANVAS_MARGIN_X + page.x_offset_dips) * zoom - self.scroll.x as f32;
        let top = top_h + page.y_offset_dips * zoom - self.scroll.y as f32;

        // Sticky Notes first (top-most compact pin targets)
        for a in doc.annotations.iter().rev() {
            if a.page_index != p_idx || a.subtype != AnnotSubtype::StickyNote {
                continue;
            }
            let cx = left + (a.bounds.left + a.bounds.right) * 0.5 * pw;
            let cy = top + (a.bounds.top + a.bounds.bottom) * 0.5 * ph;
            let half = ((22.0 * zoom.clamp(0.85, 1.35)).clamp(20.0, 28.0)) * 0.5 + 3.0;
            if mx >= cx - half && mx <= cx + half && my >= cy - half && my <= cy + half {
                return Some((a.page_index, a.annot_index));
            }
        }
        // Highlight rects
        for a in doc.annotations.iter().rev() {
            if a.page_index != p_idx || a.subtype != AnnotSubtype::Highlight {
                continue;
            }
            for nr in &a.rects {
                let l = left + nr.left * pw - 2.0;
                let r = left + nr.right * pw + 2.0;
                let t = top + nr.top * ph - 2.0;
                let b = top + nr.bottom * ph + 2.0;
                if mx >= l && mx <= r && my >= t && my <= b {
                    return Some((a.page_index, a.annot_index));
                }
            }
        }
        None
    }

    fn request_app_close(&mut self) -> bool {
        self.commit_popover(true);
        if let Some(dirty_idx) = self.tabs.iter().position(|t| t.dirty) {
            self.switch_tab(dirty_idx);
            self.pending_close_confirm = Some(CloseConfirmTarget::AppExit);
            self.needs_redraw = true;
            return false;
        }
        self.finalize_and_quit();
        true
    }

    fn finalize_and_quit(&mut self) {
        self.persist_session();
        if let Some(dm) = self.direct_manip.take() {
            dm.deactivate(self.hwnd);
        }
        self.quit_requested = true;
        unsafe {
            PostQuitMessage(0);
        }
    }

    fn save_active_tab_scroll(&mut self) {
        let sx = self.scroll.x;
        let sy = self.scroll.y;
        let sz = self.scroll.zoom;
        let sb_y = self.ui.sidebar_scroll_y;
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.saved_x = sx;
            tab.saved_y = sy;
            tab.saved_zoom = sz;
            tab.sidebar_scroll_y = sb_y;
            if tab.doc.is_some() {
                let key = normalize_path_key(&tab.path);
                self.session.file_positions.insert(
                    key,
                    FileBookmark {
                        scroll_y_unscaled: (sy / sz.max(0.05)).max(0.0),
                        zoom: sz,
                    },
                );
            }
        }
    }

    fn persist_session(&mut self) {
        self.save_active_tab_scroll();
        self.session.theme = self.ui.theme_mode;
        self.session.page_paper = self.ui.page_paper;
        self.session.layout_mode = self.layout_mode;
        self.session.show_fps = self.ui.show_fps;
        self.session.outline_open = self.ui.outline_open;
        self.session.scroll_params = self.scroll.params;
        self.session.open_tabs = self.tabs.iter().map(|t| t.path.clone()).collect();
        self.session.active_tab = self.active_tab;
        self.session.save();
    }

    fn open_pdf_path(&mut self, path: PathBuf, activate: bool) {
        self.session.touch_recent(&path);
        let key = normalize_path_key(&path);
        // If already open in a tab, switch to it cleanly instead of duplicating
        if let Some(existing) = self
            .tabs
            .iter()
            .position(|t| normalize_path_key(&t.path) == key)
        {
            if activate {
                self.home_open = false;
                self.switch_tab(existing);
            }
            return;
        }

        if activate && !self.tabs.is_empty() {
            self.save_active_tab_scroll();
        }

        let will_activate = activate || self.tabs.is_empty();
        let doc_id = if will_activate {
            self.pdf_worker.open_document(path.clone())
        } else {
            // Lazy-load background tabs (e.g. session restore or multi-file drop) on first visit
            // so opening 10+ PDFs uses zero extra I/O, PDFium RAM, or worker queue time.
            self.pdf_worker.allocate_doc_id()
        };
        let tab = TabState::new(doc_id, path.clone(), will_activate);
        self.tabs.push(tab);

        if will_activate {
            self.home_open = false;
            self.active_tab = self.tabs.len() - 1;
            self.renderer.cache.purge_other_docs_crisp(doc_id);
            self.pending_tiles.retain(|t| t.key.doc_id == doc_id);
            self.pdf_worker.set_active_document(Some(doc_id));
            self.pdf_worker.trim_caches(Some(doc_id));
            self.ui.sidebar_scroll_y = 0.0;
            self.ui.status_message = Some(format!("Opening {}...", path.display()));
            self.force_plan_refresh = true;
            self.update_window_title();
        }
        self.mark_activity();
    }

    fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || (index == self.active_tab && !self.home_open) {
            return;
        }
        self.home_open = false;
        self.commit_popover(true);
        self.ui.note_place_mode = false;
        self.sel_drag = None;
        self.save_active_tab_scroll();
        self.active_tab = index;
        let (active_doc_id, sx, sy, sz, sb_y, need_open_path) = {
            let t = &mut self.tabs[self.active_tab];
            let need_open = if t.doc.is_none() && !t.open_requested {
                t.open_requested = true;
                Some(t.path.clone())
            } else {
                None
            };
            (t.doc_id, t.saved_x, t.saved_y, t.saved_zoom, t.sidebar_scroll_y, need_open)
        };
        // Reclaim heavy crisp GPU tiles & PDFium page handles of inactive tabs (keeps capped previews).
        // Avoid synchronous DXGI Trim()/Flush() here so tab switching stays instant; idle trimmer handles it.
        self.renderer.cache.purge_other_docs_crisp(active_doc_id);
        self.renderer.purge_other_epub_docs(active_doc_id);
        self.pending_tiles.retain(|t| t.key.doc_id == active_doc_id);
        self.pdf_worker.set_active_document(Some(active_doc_id));
        if let Some(open_path) = need_open_path {
            self.ui.status_message = Some(format!("Opening {}...", open_path.display()));
            self.pdf_worker.request_open_document(active_doc_id, open_path);
        }
        self.pdf_worker.trim_caches(Some(active_doc_id));

        self.ui.sidebar_scroll_y = sb_y;
        self.scroll.restore_state(sx, sy, sz);
        self.update_bounds();
        self.update_window_title();
        self.ensure_active_notes_scanned();
        self.force_plan_refresh = true;
        self.mark_activity();
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if index == self.active_tab {
            self.commit_popover(true);
        }
        if self.tabs[index].dirty {
            self.switch_tab(index);
            self.pending_close_confirm = Some(CloseConfirmTarget::Tab(index));
            self.needs_redraw = true;
            return;
        }
        self.force_close_tab(index);
    }

    fn force_close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.pending_close_confirm == Some(CloseConfirmTarget::Tab(index)) {
            self.pending_close_confirm = None;
        }
        if index == self.active_tab {
            self.save_active_tab_scroll();
        }
        let removed = self.tabs.remove(index);
        if removed.path.exists() {
            self.closed_tabs.retain(|p| p != &removed.path);
            self.closed_tabs.push(removed.path.clone());
            if self.closed_tabs.len() > 20 {
                self.closed_tabs.remove(0);
            }
        }
        if removed.open_requested {
            self.pdf_worker.close_document(removed.doc_id);
        }
        self.renderer.cache.purge_doc(removed.doc_id);
        self.renderer.purge_epub_doc(removed.doc_id);
        self.pending_tiles.retain(|t| t.key.doc_id != removed.doc_id);
        self.force_plan_refresh = true;

        if self.tabs.is_empty() {
            self.active_tab = 0;
            self.pdf_worker.set_active_document(None);
            self.renderer.trim_gpu_memory();
            self.ui.status_message = None;
            self.ui.note_place_mode = false;
            self.scroll.reset_for_new_document(1.0);
        } else {
            if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            } else if index < self.active_tab {
                self.active_tab -= 1;
            }
            let (new_doc_id, sx, sy, sz, sb_y, need_open_path) = {
                let t = &mut self.tabs[self.active_tab];
                let need_open = if t.doc.is_none() && !t.open_requested {
                    t.open_requested = true;
                    Some(t.path.clone())
                } else {
                    None
                };
                (t.doc_id, t.saved_x, t.saved_y, t.saved_zoom, t.sidebar_scroll_y, need_open)
            };
            self.pdf_worker.set_active_document(Some(new_doc_id));
            if let Some(open_path) = need_open_path {
                self.ui.status_message = Some(format!("Opening {}...", open_path.display()));
                self.pdf_worker.request_open_document(new_doc_id, open_path);
            }
            self.pdf_worker.trim_caches(Some(new_doc_id));
            self.ui.sidebar_scroll_y = sb_y;
            self.scroll.restore_state(sx, sy, sz);
            self.update_bounds();
        }
        self.update_window_title();
        self.ensure_active_notes_scanned();
        self.mark_activity();
    }

    fn ensure_active_notes_scanned(&mut self) {
        if !self.ui.outline_open || self.ui.sidebar_tab != SidebarTab::Notes {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if let Some(ref doc) = tab.doc {
                if !doc.all_annots_scanned && !tab.annot_scan_requested {
                    tab.annot_scan_requested = true;
                    self.pdf_worker.request_annot_scan(tab.doc_id);
                }
            }
        }
    }

    fn sync_window_theme(&self) {
        let dark: BOOL = self.ui.theme_mode.is_dark().into();
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const BOOL) as *const c_void,
                std::mem::size_of::<BOOL>() as u32,
            );
        }
    }

    fn update_window_title(&mut self) {
        let title = match self.active_tab_ref() {
            Some(t) if t.dirty => format!("• {} — AtomPDF", t.title),
            Some(t) => format!("{} — AtomPDF", t.title),
            None => "AtomPDF".to_string(),
        };
        self.pending_window_title = Some(title);
    }

    fn canvas_size_dips(&self) -> (f32, f32) {
        let (vw, vh) = self.renderer.viewport_dips();
        let top_h = if self.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
        let sb_w = self.ui.effective_sidebar_w();
        ((vw - sb_w).max(1.0), (vh - top_h).max(1.0))
    }

    fn fit_width_zoom(&self) -> Option<f64> {
        self.active_doc().map(|doc| {
            let max_w = doc.max_page_width_dips.max(1.0);
            let (cw, _) = self.canvas_size_dips();
            let target_w = (cw - CANVAS_MARGIN_X * 2.0 - 16.0).max(120.0);
            (target_w / max_w) as f64
        })
    }

    fn is_fit_width_active(&self) -> bool {
        self.fit_width_zoom().is_some_and(|fz| {
            (self.scroll.target_zoom - fz).abs() / fz.max(0.01) < 0.015
        })
    }

    fn fit_width(&mut self) {
        if let Some(fz) = self.fit_width_zoom() {
            let (cw, ch) = self.canvas_size_dips();
            let at_fit = (self.scroll.target_zoom - fz).abs() / fz.max(0.01) < 0.015;
            let restored = if at_fit {
                self.active_tab_mut().and_then(|t| t.pre_fit_zoom.take())
            } else {
                None
            };
            if let Some(prev_z) = restored {
                self.scroll
                    .set_target_zoom_centered(prev_z, cw as f64, ch as f64);
            } else {
                let cur_z = self.scroll.target_zoom;
                if let Some(tab) = self.active_tab_mut() {
                    if !at_fit {
                        tab.pre_fit_zoom = Some(cur_z);
                    }
                }
                self.scroll
                    .set_target_zoom_centered(fz, cw as f64, ch as f64);
            }
            self.mark_activity();
        }
    }

    fn fit_page(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.pre_fit_zoom = None;
        }
        let target_zoom = self.active_doc().map(|doc| {
            let (cw, ch) = self.canvas_size_dips();
            let avail_h = (ch - 32.0).max(120.0);
            let avail_w = (cw - CANVAS_MARGIN_X * 2.0).max(120.0);
            let center_unscaled =
                ((self.scroll.y as f32) + ch * 0.5) / (self.scroll.zoom as f32).max(0.05);
            let page_idx = doc.current_page_at(center_unscaled);
            let page = &doc.pages[page_idx];
            let zw = avail_w / page.width_dips.max(1.0);
            let zh = avail_h / page.height_dips.max(1.0);
            (zw.min(zh) as f64, cw as f64, ch as f64)
        });
        if let Some((z, cw, ch)) = target_zoom {
            self.scroll.set_target_zoom_centered(z, cw, ch);
            self.mark_activity();
        }
    }

    fn push_nav_history(&mut self) {
        let cur_y = self.scroll.target_y;
        if let Some(tab) = self.active_tab_mut() {
            if tab.nav_back.last().map(|&y| (y - cur_y).abs() > 40.0).unwrap_or(true) {
                tab.nav_back.push(cur_y);
                if tab.nav_back.len() > 64 {
                    tab.nav_back.remove(0);
                }
            }
            tab.nav_forward.clear();
        }
    }

    fn nav_go_back(&mut self) {
        let cur_y = self.scroll.target_y;
        let target = self.active_tab_mut().and_then(|tab| {
            let prev = tab.nav_back.pop()?;
            tab.nav_forward.push(cur_y);
            Some(prev)
        });
        if let Some(y) = target {
            self.update_bounds();
            self.scroll.scroll_to_y_smooth(y);
            self.mark_activity();
        }
    }

    fn nav_go_forward(&mut self) {
        let cur_y = self.scroll.target_y;
        let target = self.active_tab_mut().and_then(|tab| {
            let next = tab.nav_forward.pop()?;
            tab.nav_back.push(cur_y);
            Some(next)
        });
        if let Some(y) = target {
            self.update_bounds();
            self.scroll.scroll_to_y_smooth(y);
            self.mark_activity();
        }
    }

    fn reopen_closed_tab(&mut self) {
        while let Some(path) = self.closed_tabs.pop() {
            if path.exists() {
                self.open_pdf_path(path, true);
                return;
            }
        }
    }

    fn reload_active_tab(&mut self) {
        let cur_y = self.scroll.y;
        let cur_zoom = self.scroll.zoom;
        let Some((doc_id, path)) = self.active_tab_mut().map(|t| {
            t.reload_restore = Some((cur_y, cur_zoom));
            t.doc = None;
            t.open_requested = true;
            (t.doc_id, t.path.clone())
        }) else {
            return;
        };
        self.pdf_worker.close_document(doc_id);
        self.renderer.cache.purge_doc(doc_id);
        self.renderer.purge_epub_doc(doc_id);
        self.pending_tiles.retain(|t| t.key.doc_id != doc_id);
        self.pdf_worker.set_active_document(Some(doc_id));
        self.pdf_worker.request_open_document(doc_id, path);
        self.force_plan_refresh = true;
        self.show_toast("Reloading document...", ToastKind::Info, 1.5);
        self.mark_activity();
    }

    fn cycle_layout_mode(&mut self) {
        let next = self.layout_mode.next();
        self.layout_mode = next;
        let cur_page = self.active_doc().map(|doc| {
            let (_, ch) = self.canvas_size_dips();
            let center = ((self.scroll.y as f32) + ch * 0.5) / (self.scroll.zoom as f32).max(0.05);
            doc.current_page_at(center)
        });
        for tab in &mut self.tabs {
            if let Some(ref mut doc) = tab.doc {
                let rot = doc.rotation_quadrants;
                doc.relayout(next, rot);
            }
        }
        self.update_bounds();
        if let Some(p_idx) = cur_page {
            self.jump_to_page_frac_inner(p_idx, 0.0, false, false);
        }
        self.force_plan_refresh = true;
        self.show_toast(format!("Layout: {}", next.label()), ToastKind::Info, 1.6);
        self.mark_activity();
    }

    fn rotate_active_tab(&mut self, delta: i8) {
        let cur_page = self.active_doc().map(|doc| {
            let (_, ch) = self.canvas_size_dips();
            let center = ((self.scroll.y as f32) + ch * 0.5) / (self.scroll.zoom as f32).max(0.05);
            doc.current_page_at(center)
        });
        let new_deg = if let Some(tab) = self.active_tab_mut() {
            if let Some(ref mut doc) = tab.doc {
                let next_rot = ((doc.rotation_quadrants as i8 + delta).rem_euclid(4)) as u8;
                let mode = doc.layout_mode;
                doc.relayout(mode, next_rot);
                Some((next_rot as u16) * 90)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(deg) = new_deg {
            self.update_bounds();
            if let Some(p_idx) = cur_page {
                self.jump_to_page_frac_inner(p_idx, 0.0, false, false);
            }
            self.force_plan_refresh = true;
            self.show_toast(format!("Rotated {}°", deg), ToastKind::Info, 1.4);
            self.mark_activity();
        }
    }

    fn jump_to_page_frac(&mut self, page_index: usize, y_frac: f32, center_in_view: bool) {
        self.jump_to_page_frac_inner(page_index, y_frac, center_in_view, true);
    }

    fn jump_to_page_frac_inner(
        &mut self,
        page_index: usize,
        y_frac: f32,
        center_in_view: bool,
        record_history: bool,
    ) {
        if record_history {
            self.push_nav_history();
        }
        let target_y = self.active_doc().and_then(|doc| {
            let page = doc.pages.get(page_index)?;
            let zoom = self.scroll.zoom;
            let doc_y = (page.y_offset_dips + page.height_dips * y_frac.clamp(0.0, 1.0)) as f64 * zoom;
            let (_, ch) = self.canvas_size_dips();
            if center_in_view {
                Some((doc_y - (ch as f64) * 0.42).max(0.0))
            } else {
                Some((doc_y - 16.0).max(0.0))
            }
        });
        if let Some(y) = target_y {
            self.update_bounds();
            self.scroll.scroll_to_y_smooth(y);
            self.mark_activity();
        }
    }

    fn trigger_search(&mut self) {
        let req = self.active_tab_mut().and_then(|tab| {
            let doc = tab.doc.as_ref()?;
            let q = tab.search_query.clone();
            if q.trim().is_empty() {
                tab.search_matches.clear();
                tab.search_active = 0;
                tab.searching = false;
                return None;
            }
            tab.searching = true;
            Some((doc.doc_id, q))
        });
        if let Some((doc_id, q)) = req {
            let gen = self.pdf_worker.start_search(doc_id, q);
            if let Some(tab) = self.active_tab_mut() {
                tab.search_gen = gen;
            }
        }
        self.needs_redraw = true;
    }

    fn step_search_match(&mut self, forward: bool) {
        let target = self.active_tab_mut().and_then(|tab| {
            if tab.search_matches.is_empty() {
                return None;
            }
            let len = tab.search_matches.len();
            if forward {
                tab.search_active = (tab.search_active + 1) % len;
            } else {
                tab.search_active = (tab.search_active + len - 1) % len;
            }
            let m = &tab.search_matches[tab.search_active];
            Some((m.page_index, m.y_frac))
        });
        if let Some((p_idx, y_frac)) = target {
            self.jump_to_page_frac(p_idx, y_frac, true);
        }
    }

    fn request_toggle_zen_mode(&mut self) {
        self.pending_zen_toggle = true;
    }

    fn apply_toggle_zen_mode(&mut self) {
        self.ui.zen_mode = !self.ui.zen_mode;
        let zen = self.ui.zen_mode;
        let hwnd = self.hwnd;
        let saved_style = self.saved_style;
        let saved_placement = self.saved_placement;
        unsafe {
            if zen {
                self.saved_style = GetWindowLongW(hwnd, GWL_STYLE);
                self.saved_placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(hwnd, &mut self.saved_placement);
                let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(mon, &mut mi).as_bool() {
                    let r = mi.rcMonitor;
                    SetWindowLongW(
                        hwnd,
                        GWL_STYLE,
                        self.saved_style & !(WS_OVERLAPPEDWINDOW.0 as i32),
                    );
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                    );
                }
            } else {
                SetWindowLongW(hwnd, GWL_STYLE, saved_style);
                let _ = SetWindowPlacement(hwnd, &saved_placement);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
        self.mark_activity();
    }

    fn mark_activity(&mut self) {
        self.last_activity_s = self.clock.now_s();
        self.ui.status_pill_alpha = 1.0;
        self.needs_redraw = true;
        self.plan_dirty = true;
    }

    fn update_bounds(&mut self) {
        if let Some(doc) = self.active_doc() {
            let max_w = doc.max_page_width_dips;
            let total_h = doc.total_height_dips;
            let (cw, ch) = self.canvas_size_dips();
            let content_w = (max_w + CANVAS_MARGIN_X * 2.0) as f64 * self.scroll.zoom;
            let content_h = total_h as f64 * self.scroll.zoom;
            self.scroll
                .update_bounds(content_w, content_h, cw as f64, ch as f64);
        }
    }

    fn handle_ui_action(&mut self, action: UiAction) {
        let (cw, ch) = self.canvas_size_dips();
        match action {
            UiAction::ToggleOutline => {
                let was_fitting_horizontally = (self.scroll.max_x - self.scroll.min_x).abs() < 4.0;
                self.ui.outline_open = !self.ui.outline_open;
                if was_fitting_horizontally {
                    if let Some(doc) = self.active_doc() {
                        let (vw, vh) = self.renderer.viewport_dips();
                        let top_h = if self.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
                        let next_sb = if self.ui.outline_open && !self.ui.zen_mode {
                            SIDEBAR_WIDTH
                        } else {
                            0.0
                        };
                        let next_cw = (vw - next_sb).max(120.0);
                        let target_w = (next_cw - CANVAS_MARGIN_X * 2.0 - 16.0).max(120.0);
                        let z = ((target_w / doc.max_page_width_dips.max(1.0)) as f64)
                            .clamp(0.4, 1.35);
                        self.scroll.set_target_zoom_centered(
                            z,
                            next_cw as f64,
                            (vh - top_h).max(1.0) as f64,
                        );
                    }
                }
                self.ensure_active_notes_scanned();
                self.mark_activity();
            }
            UiAction::SelectSidebarTab(tab) => {
                if self.ui.sidebar_tab != tab {
                    self.ui.sidebar_tab = tab;
                    self.ui.sidebar_scroll_y = 0.0;
                    self.ensure_active_notes_scanned();
                    self.needs_redraw = true;
                }
            }
            UiAction::OpenFile => {
                self.pending_open_dialog = true;
            }
            UiAction::SaveDocument => {
                self.save_active_tab();
            }
            UiAction::PrintDocument => {
                if self.active_doc().is_some() {
                    self.pending_print_dialog = true;
                }
            }
            UiAction::ToggleNotePlaceMode => {
                if self.active_tab_ref().is_some_and(|t| t.selection.is_some()) {
                    let idx = self.last_highlight_idx;
                    self.highlight_current_selection(idx, true);
                } else if self.active_doc().is_some() {
                    self.ui.note_place_mode = !self.ui.note_place_mode;
                    if self.ui.note_place_mode {
                        self.show_toast(
                            "Sticky Note mode — click page to pin (Esc to cancel)",
                            ToastKind::Info,
                            4.0,
                        );
                    } else {
                        self.ui.toast_message = None;
                        self.ui.toast_alpha = 0.0;
                        self.needs_redraw = true;
                    }
                }
            }
            UiAction::SelectTab(idx) => self.switch_tab(idx),
            UiAction::CloseTab(idx) => self.close_tab(idx),
            UiAction::ToggleSearch => {
                self.commit_popover(true);
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.is_some() {
                        tab.search_open = !tab.search_open;
                        if tab.search_open && !tab.search_query.is_empty() {
                            self.trigger_search();
                        }
                    }
                }
                self.mark_activity();
            }
            UiAction::SearchPrev => self.step_search_match(false),
            UiAction::SearchNext => self.step_search_match(true),
            UiAction::SearchClose => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.search_open = false;
                }
                self.needs_redraw = true;
            }
            UiAction::SearchInputFocus => {
                self.commit_popover(true);
                self.needs_redraw = true;
            }
            UiAction::OutlineJump { page_index, y_milli } => {
                let frac = if y_milli >= 0 {
                    (y_milli as f32 / 1000.0).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                self.jump_to_page_frac(page_index, frac, false);
            }
            UiAction::AnnotJump {
                page_index,
                annot_index,
            } => {
                let y_frac = self.active_doc().and_then(|d| {
                    d.annotations
                        .iter()
                        .find(|a| a.page_index == page_index && a.annot_index == annot_index)
                        .map(|a| (a.bounds.top + a.bounds.bottom) * 0.5)
                });
                if let Some(yf) = y_frac {
                    self.jump_to_page_frac(page_index, yf, true);
                }
                self.open_popover_for(page_index, annot_index);
            }
            UiAction::OpenAnnotPopover {
                page_index,
                annot_index,
            } => {
                self.open_popover_for(page_index, annot_index);
            }
            UiAction::HighlightSelection(swatch_idx) => {
                self.highlight_current_selection(swatch_idx, false);
            }
            UiAction::HighlightAndNote => {
                let idx = self.last_highlight_idx;
                self.highlight_current_selection(idx, true);
            }
            UiAction::CopySelection => {
                self.copy_current_selection();
            }
            UiAction::PopoverSetColor(swatch_idx) => {
                let idx = swatch_idx.min(HIGHLIGHT_SWATCHES.len() - 1);
                self.last_highlight_idx = idx;
                let rgb = HIGHLIGHT_SWATCHES[idx].1;
                let cmd = self.tabs.get_mut(self.active_tab).and_then(|tab| {
                    let pop = tab.popover.as_mut()?;
                    pop.color_rgb = rgb;
                    if let Some(ref mut doc) = tab.doc {
                        if let Some(a) = doc.annotations.iter_mut().find(|a| {
                            a.page_index == pop.page_index && a.annot_index == pop.annot_index
                        }) {
                            a.color_rgb = rgb;
                        }
                    }
                    Some(AnnotCommand::Update {
                        doc_id: tab.doc_id,
                        page_index: pop.page_index,
                        annot_index: pop.annot_index,
                        color_rgb: Some(rgb),
                        contents: None,
                    })
                });
                if let Some(c) = cmd {
                    self.pdf_worker.send_annot_command(c);
                    self.needs_redraw = true;
                }
            }
            UiAction::PopoverInputFocus => {
                self.needs_redraw = true;
            }
            UiAction::PopoverDelete => {
                let cmd = self.tabs.get_mut(self.active_tab).and_then(|tab| {
                    let pop = tab.popover.take()?;
                    Some(AnnotCommand::Delete {
                        doc_id: tab.doc_id,
                        page_index: pop.page_index,
                        annot_index: pop.annot_index,
                    })
                });
                if let Some(c) = cmd {
                    self.pdf_worker.send_annot_command(c);
                    self.needs_redraw = true;
                }
            }
            UiAction::PopoverSaveClose => {
                self.commit_popover(true);
            }
            UiAction::ConfirmSaveAndClose => {
                if let Some(target) = self.pending_close_confirm.take() {
                    self.close_after_save = Some(target);
                    match target {
                        CloseConfirmTarget::Tab(idx) => self.save_tab(idx),
                        CloseConfirmTarget::AppExit => {
                            if let Some(dirty_idx) = self.tabs.iter().position(|t| t.dirty) {
                                self.save_tab(dirty_idx);
                            } else {
                                self.finalize_and_quit();
                            }
                        }
                    }
                }
            }
            UiAction::ConfirmDiscardAndClose => {
                if let Some(target) = self.pending_close_confirm.take() {
                    self.close_after_save = None;
                    match target {
                        CloseConfirmTarget::Tab(idx) => self.force_close_tab(idx),
                        CloseConfirmTarget::AppExit => self.finalize_and_quit(),
                    }
                }
            }
            UiAction::ConfirmCancel => {
                self.pending_close_confirm = None;
                self.close_after_save = None;
                self.needs_redraw = true;
            }
            UiAction::WinMinimize => {
                self.pending_win_cmd = Some(WinCmd::Minimize);
            }
            UiAction::WinMaximize => {
                self.pending_win_cmd = Some(WinCmd::ToggleMaximize);
            }
            UiAction::WinClose => {
                self.request_app_close();
            }
            UiAction::ZoomIn => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.pre_fit_zoom = None;
                }
                let z = next_zoom_step(self.scroll.target_zoom);
                self.scroll.set_target_zoom_centered(z, cw as f64, ch as f64);
                self.mark_activity();
            }
            UiAction::ZoomOut => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.pre_fit_zoom = None;
                }
                let z = prev_zoom_step(self.scroll.target_zoom);
                self.scroll.set_target_zoom_centered(z, cw as f64, ch as f64);
                self.mark_activity();
            }
            UiAction::ZoomReset => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.pre_fit_zoom = None;
                }
                self.scroll.set_target_zoom_centered(1.0, cw as f64, ch as f64);
                self.mark_activity();
            }
            UiAction::FitWidth => self.fit_width(),
            UiAction::CycleLayoutMode => self.cycle_layout_mode(),
            UiAction::RotateCw => self.rotate_active_tab(1),
            UiAction::PrevPage => {
                if let Some(doc) = self.active_doc() {
                    let (_, ch) = self.canvas_size_dips();
                    let center_unscaled = ((self.scroll.y as f32) + ch * 0.5) / (self.scroll.zoom as f32).max(0.05);
                    let cur = doc.current_page_at(center_unscaled);
                    if cur > 0 {
                        self.jump_to_page_frac(cur - 1, 0.0, false);
                    }
                }
            }
            UiAction::NextPage => {
                if let Some(doc) = self.active_doc() {
                    let (_, ch) = self.canvas_size_dips();
                    let center_unscaled = ((self.scroll.y as f32) + ch * 0.5) / (self.scroll.zoom as f32).max(0.05);
                    let cur = doc.current_page_at(center_unscaled);
                    if cur + 1 < doc.pages.len() {
                        self.jump_to_page_frac(cur + 1, 0.0, false);
                    }
                }
            }
            UiAction::GoHome => {
                self.ui.recent_menu = None;
                if self.tabs.is_empty() {
                    self.home_open = true;
                } else {
                    self.home_open = !self.home_open;
                }
                if self.home_open {
                    self.ui.home_scroll_y = 0.0;
                    self.ensure_recent_thumbnails();
                }
                self.needs_redraw = true;
            }
            UiAction::OpenRecent(idx) | UiAction::RecentMenuOpen(idx) => {
                self.ui.recent_menu = None;
                if let Some(p) = self.session.recent_files.get(idx).cloned() {
                    if p.exists() {
                        self.open_pdf_path(p, true);
                    } else {
                        self.session.remove_recent(idx);
                        self.persist_session();
                        self.show_toast("File no longer exists", ToastKind::Error, 2.4);
                    }
                }
            }
            UiAction::RecentMenuShowInFolder(idx) => {
                self.ui.recent_menu = None;
                if let Some(p) = self.session.recent_files.get(idx).cloned() {
                    if p.exists() {
                        let _ = std::process::Command::new("explorer.exe")
                            .arg(format!("/select,{}", p.display()))
                            .spawn();
                    } else if let Some(parent) = p.parent().filter(|d| d.exists()) {
                        let _ = std::process::Command::new("explorer.exe").arg(parent).spawn();
                    } else {
                        self.show_toast("File no longer exists", ToastKind::Error, 2.4);
                    }
                }
                self.needs_redraw = true;
            }
            UiAction::RecentMenuTogglePin(idx) => {
                self.ui.recent_menu = None;
                if let Some(p) = self.session.recent_files.get(idx).cloned() {
                    let now_pinned = self.session.toggle_pin(&p);
                    self.persist_session();
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Document".to_string());
                    let msg = if now_pinned {
                        format!("Pinned {name}")
                    } else {
                        format!("Unpinned {name}")
                    };
                    self.show_toast(msg, ToastKind::Info, 1.8);
                }
                self.needs_redraw = true;
            }
            UiAction::RecentMenuRemove(idx) => {
                self.ui.recent_menu = None;
                if self.session.remove_recent(idx).is_some() {
                    self.persist_session();
                }
                self.needs_redraw = true;
            }
            UiAction::ToggleThemeMenu => {
                self.ui.theme_menu_open = !self.ui.theme_menu_open;
                if self.ui.theme_menu_open {
                    self.ui.tuning_open = false;
                }
                self.needs_redraw = true;
            }
            UiAction::SelectTheme(mode) => {
                self.ui.theme_mode = mode;
                self.sync_window_theme();
                self.mark_activity();
            }
            UiAction::CycleTheme => {
                self.ui.theme_mode = self.ui.theme_mode.next();
                self.sync_window_theme();
                self.mark_activity();
            }
            UiAction::SelectPagePaper(paper) => {
                self.ui.page_paper = paper;
                self.mark_activity();
            }
            UiAction::ToggleTuningPanel => {
                self.ui.tuning_open = !self.ui.tuning_open;
                if self.ui.tuning_open {
                    self.ui.theme_menu_open = false;
                }
                self.needs_redraw = true;
            }
            UiAction::SelectPreset(preset) => {
                self.scroll.set_preset(preset);
                self.mark_activity();
            }
            UiAction::SliderSmoothness
            | UiAction::SliderWheelSpeed
            | UiAction::SliderTouchpadGain => {}
        }
    }

    fn update_slider_from_x(&mut self, action: UiAction, mouse_x: f32) {
        let Some(target) = self.ui.hit_targets.iter().find(|t| t.action == action) else {
            return;
        };
        let w = (target.rect.right - target.rect.left).max(1.0);
        let norm = ((mouse_x - target.rect.left) / w).clamp(0.0, 1.0) as f64;
        match action {
            UiAction::SliderSmoothness => {
                self.scroll.params.wheel_smooth_s = 0.02 + norm * 0.22;
                self.scroll.params.zoom_smooth_s =
                    (self.scroll.params.wheel_smooth_s * 0.72).clamp(0.015, 0.16);
                self.scroll.params.preset = ScrollPreset::DrawboardSilky;
            }
            UiAction::SliderWheelSpeed => {
                self.scroll.params.wheel_step_dips = 60.0 + norm * 160.0;
            }
            UiAction::SliderTouchpadGain => {
                self.scroll.params.touchpad_gain = 0.5 + norm * 1.5;
            }
            _ => {}
        }
        self.needs_redraw = true;
    }

    fn process_pdf_events(&mut self) {
        let events = self.pdf_worker.drain_events();
        if events.is_empty() {
            return;
        }
        for ev in events {
            match ev {
                PdfEvent::DocumentOpened { doc_id, path, result } => {
                    let tab_pos = self.tabs.iter().position(|t| t.doc_id == doc_id);
                    match (tab_pos, result) {
                        (Some(pos), Ok(meta)) => {
                            let (cw, _) = self.canvas_size_dips();
                            let default_fit_w = ((cw - CANVAS_MARGIN_X * 2.0 - 20.0).max(200.0)
                                / meta.max_page_width_dips.max(1.0))
                            .clamp(0.5, 1.35) as f64;

                            // Apply user's active layout mode (Single / Facing / Book) immediately.
                            let mut meta = meta;
                            if self.layout_mode != PageLayoutMode::Single {
                                meta.relayout(self.layout_mode, 0);
                            }

                            // Restore remembered Sumatra-style scroll position & zoom (or F5 reload state)!
                            let key = normalize_path_key(&path);
                            let reload_pos = self.tabs[pos].reload_restore.take();
                            let (init_y, init_zoom) = if let Some((ry, rz)) = reload_pos {
                                (ry, rz)
                            } else {
                                match self.session.file_positions.get(&key) {
                                    Some(bm) => (bm.scroll_y_unscaled * bm.zoom, bm.zoom),
                                    None => (0.0, default_fit_w),
                                }
                            };

                            self.tabs[pos].title = meta.title.clone();
                            self.tabs[pos].annot_scan_requested = meta.all_annots_scanned;
                            self.tabs[pos].doc = Some(meta);
                            self.tabs[pos].saved_x = 0.0;
                            self.tabs[pos].saved_y = init_y;
                            self.tabs[pos].saved_zoom = init_zoom;

                            if pos == self.active_tab {
                                self.ui.status_message = None;
                                self.scroll.restore_state(0.0, init_y, init_zoom);
                                self.update_bounds();
                                self.update_window_title();
                                self.ensure_active_notes_scanned();
                                self.force_plan_refresh = true;
                                self.mark_activity();
                            } else {
                                self.needs_redraw = true;
                            }
                        }
                        (Some(pos), Err(err)) => {
                            self.tabs.remove(pos);
                            if self.active_tab >= self.tabs.len() && !self.tabs.is_empty() {
                                self.active_tab = self.tabs.len() - 1;
                            }
                            if let Some(t) = self.tabs.get_mut(self.active_tab) {
                                let aid = t.doc_id;
                                self.pdf_worker.set_active_document(Some(aid));
                                if t.doc.is_none() && !t.open_requested {
                                    t.open_requested = true;
                                    self.pdf_worker.request_open_document(aid, t.path.clone());
                                }
                                self.force_plan_refresh = true;
                            } else {
                                self.pdf_worker.set_active_document(None);
                            }
                            self.ui.status_message = Some(err);
                            self.update_window_title();
                            self.needs_redraw = true;
                        }
                        (None, _) => {}
                    }
                }
                PdfEvent::TileRendered(tile) => {
                    let belongs_open = self.tabs.iter().any(|t| t.doc_id == tile.key.doc_id);
                    if belongs_open {
                        // Queue tile uploads so paced GPU transfer never causes a mid-scroll frame drop!
                        self.pending_tiles.push_back(tile);
                        self.needs_redraw = true;
                    }
                }
                PdfEvent::SearchFinished {
                    doc_id,
                    search_gen,
                    matches,
                } => {
                    let mut jump_to: Option<(usize, f32)> = None;
                    let cur_page = self.active_doc().map(|doc| {
                        let (_, ch) = self.canvas_size_dips();
                        let center =
                            ((self.scroll.y as f32) + ch * 0.5) / (self.scroll.zoom as f32).max(0.05);
                        doc.current_page_at(center)
                    }).unwrap_or(0);

                    if let Some((pos, tab)) = self
                        .tabs
                        .iter_mut()
                        .enumerate()
                        .find(|(_, t)| t.doc_id == doc_id)
                    {
                        if tab.search_gen == search_gen {
                            tab.searching = false;
                            // Pick first match at or after the page the reader is currently viewing!
                            let start_idx = matches
                                .iter()
                                .position(|m| m.page_index >= cur_page)
                                .unwrap_or(0);
                            tab.search_active = start_idx;
                            if pos == self.active_tab {
                                if let Some(m) = matches.get(start_idx) {
                                    jump_to = Some((m.page_index, m.y_frac));
                                }
                            }
                            tab.search_matches = matches;
                            self.needs_redraw = true;
                        }
                    }
                    if let Some((p_idx, y_frac)) = jump_to {
                        self.jump_to_page_frac(p_idx, y_frac, true);
                    }
                }
                PdfEvent::AnnotationsLoaded {
                    doc_id,
                    annotations,
                } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.doc_id == doc_id) {
                        tab.annot_scan_requested = true;
                        if let Some(ref mut doc) = tab.doc {
                            doc.annotations = annotations;
                            doc.all_annots_scanned = true;
                            self.needs_redraw = true;
                        }
                    }
                }
                PdfEvent::PageAnnotationsDiscovered {
                    doc_id,
                    page_index,
                    page_annots,
                } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.doc_id == doc_id) {
                        if let Some(ref mut doc) = tab.doc {
                            doc.replace_page_annotations(page_index, page_annots);
                            self.needs_redraw = true;
                        }
                    }
                }
                PdfEvent::SelectionReady {
                    doc_id,
                    sel_gen,
                    selection,
                } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.doc_id == doc_id) {
                        if sel_gen >= tab.sel_gen {
                            tab.sel_gen = sel_gen;
                            tab.selection = selection;
                            self.needs_redraw = true;
                        }
                    }
                }
                PdfEvent::PageAnnotationsMutated {
                    doc_id,
                    page_index,
                    page_annots,
                    select_annot_index,
                    open_popover,
                } => {
                    let mut should_open: Option<(usize, usize)> = None;
                    if let Some((pos, tab)) = self
                        .tabs
                        .iter_mut()
                        .enumerate()
                        .find(|(_, t)| t.doc_id == doc_id)
                    {
                        if let Some(ref mut doc) = tab.doc {
                            doc.replace_page_annotations(page_index, page_annots);
                        }
                        tab.dirty = true;
                        if open_popover && pos == self.active_tab {
                            if let Some(ai) = select_annot_index {
                                should_open = Some((page_index, ai));
                            }
                        }
                    }
                    // Selective GPU cache invalidation: re-render ONLY the modified page!
                    self.renderer.cache.purge_page(doc_id, page_index);
                    self.pending_tiles
                        .retain(|t| !(t.key.doc_id == doc_id && t.key.page_index == page_index));
                    self.force_plan_refresh = true;
                    self.update_window_title();
                    if let Some((pi, ai)) = should_open {
                        self.open_popover_for(pi, ai);
                    }
                    self.mark_activity();
                }
                PdfEvent::DocumentSaved { doc_id, result } => {
                    let mut saved_title = None;
                    let mut saved_pos = None;
                    if let Some((pos, tab)) = self
                        .tabs
                        .iter_mut()
                        .enumerate()
                        .find(|(_, t)| t.doc_id == doc_id)
                    {
                        tab.saving = false;
                        saved_pos = Some(pos);
                        if result.is_ok() {
                            tab.dirty = false;
                            saved_title = Some(tab.title.clone());
                        }
                    }
                    self.update_window_title();
                    match result {
                        Ok(_bytes) => {
                            let name = saved_title.unwrap_or_else(|| "PDF".to_string());
                            self.show_toast(format!("Saved {name}"), ToastKind::Success, 2.4);
                            if let Some(target) = self.close_after_save {
                                match target {
                                    CloseConfirmTarget::Tab(idx) => {
                                        self.close_after_save = None;
                                        if saved_pos == Some(idx) {
                                            self.force_close_tab(idx);
                                        }
                                    }
                                    CloseConfirmTarget::AppExit => {
                                        if let Some(next_dirty) =
                                            self.tabs.iter().position(|t| t.dirty)
                                        {
                                            self.save_tab(next_dirty);
                                        } else {
                                            self.close_after_save = None;
                                            self.finalize_and_quit();
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            self.close_after_save = None;
                            self.show_toast(err, ToastKind::Error, 4.5);
                        }
                    }
                }
                PdfEvent::PrintFinished { doc_id: _, result } => match result {
                    Ok(pages) => {
                        let label = if pages == 1 {
                            "Printed 1 page".to_string()
                        } else {
                            format!("Printed {pages} pages")
                        };
                        self.show_toast(label, ToastKind::Success, 2.6);
                    }
                    Err(err) => {
                        self.show_toast(err, ToastKind::Error, 4.5);
                    }
                },
                PdfEvent::LinkResolved { doc_id, target } => {
                    if self.active_doc().map(|d| d.doc_id) == Some(doc_id) {
                        match target {
                            PdfLinkTarget::Page { page_index, y_frac } => {
                                self.jump_to_page_frac(page_index, y_frac.unwrap_or(0.0), false);
                            }
                            PdfLinkTarget::Uri(url) => {
                                let lower = url.to_ascii_lowercase();
                                if lower.starts_with("http://")
                                    || lower.starts_with("https://")
                                    || lower.starts_with("mailto:")
                                {
                                    let _ = std::process::Command::new("explorer.exe")
                                        .arg(&url)
                                        .spawn();
                                }
                            }
                        }
                    }
                }
                PdfEvent::ThumbnailReady {
                    path,
                    width,
                    height,
                    bgra,
                } => {
                    let key = normalize_path_key(&path);
                    self.renderer
                        .upload_thumbnail(key, width, height, bgra.as_deref());
                    self.needs_redraw = true;
                }
            }
        }
    }

    /// Uploads queued PDFium tiles with frame-budget pacing:
    /// at most 1 bitmap upload per 120Hz frame while scrolling so large 2.5K textures
    /// never cause micro-stutter, and up to 3 per frame when stationary for instant paint.
    fn flush_pending_tiles(&mut self, animating: bool) {
        if self.pending_tiles.is_empty() {
            return;
        }
        let active_doc_id = self.active_doc().map(|d| d.doc_id);
        let budget = if animating { 2 } else { 4 };
        for _ in 0..budget {
            // Prefer uploading tiles for the active document first
            let next_pos = active_doc_id
                .and_then(|aid| {
                    self.pending_tiles
                        .iter()
                        .position(|t| t.key.doc_id == aid && !t.key.is_preview)
                        .or_else(|| self.pending_tiles.iter().position(|t| t.key.doc_id == aid))
                })
                .unwrap_or(0);
            let Some(tile) = self.pending_tiles.remove(next_pos) else {
                break;
            };
            if self.tabs.iter().any(|t| t.doc_id == tile.key.doc_id) {
                self.renderer.upload_tile(tile, active_doc_id);
                self.needs_redraw = true;
            }
        }
        if !self.pending_tiles.is_empty() {
            self.needs_redraw = true;
        }
    }

    fn tick_and_render(&mut self) -> bool {
        let now = self.clock.now_s();
        // Snap near-1-VSync frame intervals to exact DWM hardware refresh period
        // to eliminate sub-pixel micro-judder during slow smooth scrolling!
        let dt = if self.was_idle {
            self.was_idle = false;
            self.refresh_period_s
        } else {
            let raw = (now - self.last_frame_s).clamp(0.001, 0.033);
            let r = self.refresh_period_s;
            if (raw - r).abs() < r * 0.38 {
                r
            } else if (raw - 2.0 * r).abs() < r * 0.30 {
                2.0 * r
            } else {
                raw
            }
        };
        self.last_frame_s = now;

        if self.scroll.animating || self.direct_manip.as_ref().is_some_and(|d| d.is_active()) {
            let inst_fps = (1.0 / dt) as f32;
            self.ui.fps_smoothed =
                self.ui.fps_smoothed * 0.88 + inst_fps.clamp(15.0, 360.0) * 0.12;
        }

        // 1. Smoothly animate Outline sidebar width (180ms exponential ease-out)
        let target_sb = if self.ui.outline_open && !self.ui.zen_mode {
            SIDEBAR_WIDTH
        } else {
            0.0
        };
        let mut sidebar_animating = false;
        if (self.ui.sidebar_width_cur - target_sb).abs() > 0.25 {
            let alpha = 1.0 - (-18.0 * dt as f32).exp();
            self.ui.sidebar_width_cur += (target_sb - self.ui.sidebar_width_cur) * alpha;
            if (self.ui.sidebar_width_cur - target_sb).abs() <= 0.25 {
                self.ui.sidebar_width_cur = target_sb;
            } else {
                sidebar_animating = true;
            }
            self.needs_redraw = true;
            self.plan_dirty = true;
        } else {
            self.ui.sidebar_width_cur = target_sb;
        }

        // 2. Poll DirectManipulation (Windows native Precision Touchpad & Touch)
        let mut dm_active = false;
        if let Some(ref mut dm) = self.direct_manip {
            let dpi = self.renderer.dpi_scale as f64;
            let anchor_x_px = self.cursor_dips.0 as f64 * dpi;
            let anchor_y_px = self.cursor_dips.1 as f64 * dpi;
            let delta = dm.poll_frame(now, anchor_x_px, anchor_y_px);
            if delta.active {
                dm_active = true;
                if delta.dx_px.abs() > 1e-4
                    || delta.dy_px.abs() > 1e-4
                    || (delta.scale_ratio - 1.0).abs() > 1e-5
                {
                    let inv_dpi = 1.0 / dpi;
                    let top_h = if self.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
                    let sb_w = self.ui.effective_sidebar_w();
                    let ax = (self.cursor_dips.0 - sb_w).max(0.0) as f64;
                    let ay = (self.cursor_dips.1 - top_h).max(0.0) as f64;
                    self.update_bounds();
                    self.scroll.apply_direct_manipulation_delta(
                        delta.dx_px * inv_dpi,
                        delta.dy_px * inv_dpi,
                        delta.scale_ratio,
                        ax,
                        ay,
                        delta.in_inertia,
                    );
                    self.mark_activity();
                }
            }
        }

        // 3. Drain background PDFium events & pace GPU tile uploads
        self.process_pdf_events();

        // 4. Advance 120Hz smooth scroll physics
        self.update_bounds();
        let prev_x = self.scroll.x;
        let prev_y = self.scroll.y;
        let prev_z = self.scroll.zoom;
        let still_animating = self.scroll.step(dt, now);
        self.update_bounds();

        self.flush_pending_tiles(still_animating || dm_active);

        if (self.scroll.x - prev_x).abs() > 0.015
            || (self.scroll.y - prev_y).abs() > 0.015
            || (self.scroll.zoom - prev_z).abs() > 1e-4
        {
            self.needs_redraw = true;
            self.plan_dirty = true;
            self.last_activity_s = now;
            self.ui.status_pill_alpha = 1.0;
        }

        // 5. Gently fade floating status pill after 1.6s idle
        let idle_s = now - self.last_activity_s;
        let mut pill_animating = false;
        let pill_hover = self.ui.status_pill_rect.is_some_and(|r| {
            let (mx, my) = self.cursor_dips;
            mx >= r.left - 12.0 && mx <= r.right + 12.0 && my >= r.top - 12.0 && my <= r.bottom + 16.0
        });
        if self.active_doc().is_some() && !still_animating && !dm_active && idle_s > 1.6 {
            let target_alpha = if self.ui.tuning_open || self.ui.theme_menu_open || self.ui.scrollbar_hover || pill_hover {
                1.0
            } else {
                0.0
            };
            if (self.ui.status_pill_alpha - target_alpha).abs() > 0.01 {
                self.ui.status_pill_alpha +=
                    (target_alpha - self.ui.status_pill_alpha) * (1.0 - (-7.0 * dt as f32).exp());
                if (self.ui.status_pill_alpha - target_alpha).abs() <= 0.01 {
                    self.ui.status_pill_alpha = target_alpha;
                } else {
                    pill_animating = true;
                }
                self.needs_redraw = true;
            }
        }

        // 5b. Gently fade transient toast pill after its display window
        let mut toast_animating = false;
        if self.ui.toast_message.is_some() && !self.ui.note_place_mode && now > self.toast_until_s {
            if self.ui.toast_alpha > 0.01 {
                self.ui.toast_alpha *= (-8.0 * dt as f32).exp();
                if self.ui.toast_alpha <= 0.02 {
                    self.ui.toast_alpha = 0.0;
                    self.ui.toast_message = None;
                } else {
                    toast_animating = true;
                }
                self.needs_redraw = true;
            }
        }

        // 5c. Gently trim evicted GPU texture pools once completely idle (zero scroll impact)
        if !still_animating
            && !dm_active
            && idle_s > 2.5
            && self.renderer.cache.evicted_bytes_since_trim() >= 16 * 1024 * 1024
        {
            self.renderer.trim_gpu_memory();
        }

        // 6. Update background PDFium render plan ONLY when visible pages/scale/tile window changed!
        if self.plan_dirty || self.force_plan_refresh {
            self.plan_dirty = false;
            if let Some(doc) = self.tabs.get(self.active_tab).and_then(|t| t.doc.as_ref()) {
                let top_h = if self.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };
                let sb_w = self.ui.effective_sidebar_w();
                let sig = self
                    .renderer
                    .compute_plan_signature(doc, &self.scroll, top_h, sb_w);
                if self.force_plan_refresh || self.last_plan_sig != Some(sig) {
                    self.force_plan_refresh = false;
                    self.last_plan_sig = Some(sig);
                    let jobs = self
                        .renderer
                        .build_render_plan(doc, &self.scroll, top_h, sb_w);
                    let cached = self.renderer.cache.keys_snapshot();
                    self.pdf_worker.update_render_plan(jobs, &cached);
                }
            }
        }

        // 7. Present GPU frame at exact 120Hz VSync
        if self.needs_redraw
            || still_animating
            || dm_active
            || pill_animating
            || toast_animating
            || sidebar_animating
        {
            self.needs_redraw = false;
            let home_visible = self.home_open || self.tabs.is_empty();
            if home_visible && !self.session.recent_files.is_empty() {
                self.ensure_recent_thumbnails();
            }
            let tabs_view: Vec<TabLabel<'_>> = self
                .tabs
                .iter()
                .enumerate()
                .map(|(i, t)| TabLabel {
                    title: &t.title,
                    active: i == self.active_tab,
                    dirty: t.dirty,
                })
                .collect();

            let caret_vis = true;
            let (s_open, s_query, s_searching, s_matches, s_active) =
                match self.tabs.get(self.active_tab) {
                    Some(t) => (
                        t.search_open,
                        t.search_query.as_str(),
                        t.searching,
                        t.search_matches.as_slice(),
                        t.search_active,
                    ),
                    None => (false, "", false, &[][..], 0),
                };
            let search_view = SearchUiView {
                open: s_open,
                query: s_query,
                searching: s_searching,
                matches: s_matches,
                active_index: s_active,
                caret_visible: caret_vis,
            };

            let active_tab_ref = self.tabs.get(self.active_tab);
            let active_doc = active_tab_ref.and_then(|t| t.doc.as_ref());
            let active_sel = active_tab_ref.and_then(|t| t.selection.as_ref());
            let active_pop = active_tab_ref.and_then(|t| {
                t.popover.as_ref().map(|p| PopoverUiView {
                    page_index: p.page_index,
                    annot_index: p.annot_index,
                    subtype: p.subtype,
                    color_rgb: p.color_rgb,
                    text: p.text.as_str(),
                    caret_visible: caret_vis,
                })
            });
            let confirm_label: Option<String> = self.pending_close_confirm.map(|target| match target {
                CloseConfirmTarget::Tab(idx) => {
                    let name = self.tabs.get(idx).map(|t| t.title.as_str()).unwrap_or("PDF");
                    format!("Save changes to {name}?")
                }
                CloseConfirmTarget::AppExit => {
                    let dirty_cnt = self.tabs.iter().filter(|t| t.dirty).count();
                    if dirty_cnt > 1 {
                        format!("Save changes to {dirty_cnt} modified PDFs?")
                    } else {
                        let name = self
                            .tabs
                            .iter()
                            .find(|t| t.dirty)
                            .map(|t| t.title.as_str())
                            .unwrap_or("PDF");
                        format!("Save changes to {name} before exiting?")
                    }
                }
            });
            let window_maximized = unsafe { IsZoomed(self.hwnd).as_bool() };
            let p3_view = Phase3UiView {
                selection: active_sel,
                selection_dragging: self.sel_drag.as_ref().is_some_and(|d| d.active),
                last_highlight_idx: self.last_highlight_idx,
                popover: active_pop,
                confirm_close_label: confirm_label.as_deref(),
                window_maximized,
                active_tab_dirty: active_tab_ref.is_some_and(|t| t.dirty),
                fit_active: self.is_fit_width_active(),
                home_open: home_visible,
                recent_files: &self.session.recent_files,
                pinned_files: &self.session.pinned_files,
            };

            self.renderer.render_frame(
                active_doc,
                &tabs_view,
                &search_view,
                &p3_view,
                &self.scroll,
                dm_active,
                &mut self.ui,
            );
            return true;
        }
        false
    }

    fn is_actively_animating(&self) -> bool {
        let now = self.clock.now_s();
        let target_sb = if self.ui.outline_open && !self.ui.zen_mode {
            SIDEBAR_WIDTH
        } else {
            0.0
        };
        let sidebar_moving = (self.ui.sidebar_width_cur - target_sb).abs() > 0.25;
        let idle_s = now - self.last_activity_s;
        let pill_fading = self.active_doc().is_some()
            && self.ui.status_pill_alpha > 0.01
            && !self.ui.tuning_open
            && !self.ui.theme_menu_open
            && !self.ui.scrollbar_hover
            && idle_s >= 1.55
            && idle_s < 2.6;
        let toast_fading = self.ui.toast_message.is_some()
            && !self.ui.note_place_mode
            && self.ui.toast_alpha > 0.01
            && now >= self.toast_until_s - 0.05;

        self.scroll.animating
            || self.needs_redraw
            || !self.pending_tiles.is_empty()
            || pill_fading
            || toast_fading
            || sidebar_moving
            || self
                .direct_manip
                .as_ref()
                .is_some_and(|d| d.needs_polling(now))
    }
}

fn is_key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

fn loword_i16(v: usize) -> i16 {
    (v & 0xFFFF) as u16 as i16
}

fn hiword_i16(v: usize) -> i16 {
    ((v >> 16) & 0xFFFF) as u16 as i16
}

fn read_clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return None;
        }
        let result = (|| {
            let h: HANDLE = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hglobal = HGLOBAL(h.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 8192 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(s)
        })();
        let _ = CloseClipboard();
        result
    }
}

fn write_clipboard_text(hwnd: HWND, text: &str) -> bool {
    let mut normalized = String::with_capacity(text.len() + 16);
    let mut prev_cr = false;
    for ch in text.chars() {
        if ch == '\n' && !prev_cr {
            normalized.push('\r');
        }
        normalized.push(ch);
        prev_cr = ch == '\r';
    }
    let wide: Vec<u16> = normalized.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return false;
        }
        let ok = (|| {
            if EmptyClipboard().is_err() {
                return false;
            }
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
                return false;
            };
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                let _ = GlobalFree(hmem);
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            let _ = GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_err() {
                let _ = GlobalFree(hmem);
                return false;
            }
            true
        })();
        let _ = CloseClipboard();
        ok
    }
}

fn show_open_pdf_dialog(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let all_name = w!("Documents (*.pdf; *.epub)");
        let all_spec = w!("*.pdf;*.epub");
        let pdf_name = w!("PDF Documents (*.pdf)");
        let pdf_spec = w!("*.pdf");
        let epub_name = w!("EPUB E-Books (*.epub)");
        let epub_spec = w!("*.epub");
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: all_name,
                pszSpec: all_spec,
            },
            COMDLG_FILTERSPEC {
                pszName: pdf_name,
                pszSpec: pdf_spec,
            },
            COMDLG_FILTERSPEC {
                pszName: epub_name,
                pszSpec: epub_spec,
            },
        ];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetFileTypeIndex(1);
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);

        if dialog.Show(owner).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        path_str.map(PathBuf::from)
    }
}

fn show_print_dialog(owner: HWND, page_count: usize) -> Option<(isize, usize, usize, u16)> {
    use windows::Win32::UI::Controls::Dialogs::{
        PrintDlgW, PD_NOSELECTION, PD_PAGENUMS, PD_RETURNDC, PD_USEDEVMODECOPIESANDCOLLATE,
        PRINTDLGW,
    };
    if page_count == 0 {
        return None;
    }
    let max_p = page_count.min(u16::MAX as usize) as u16;
    let mut pd = PRINTDLGW {
        lStructSize: std::mem::size_of::<PRINTDLGW>() as u32,
        hwndOwner: owner,
        Flags: PD_RETURNDC | PD_USEDEVMODECOPIESANDCOLLATE | PD_NOSELECTION,
        nFromPage: 1,
        nToPage: max_p,
        nMinPage: 1,
        nMaxPage: max_p,
        nCopies: 1,
        ..Default::default()
    };
    let ok = unsafe { PrintDlgW(&mut pd).as_bool() };
    unsafe {
        if !pd.hDevMode.is_invalid() {
            let _ = GlobalFree(pd.hDevMode);
        }
        if !pd.hDevNames.is_invalid() {
            let _ = GlobalFree(pd.hDevNames);
        }
    }
    if !ok || pd.hDC.is_invalid() {
        return None;
    }
    let (start_p, end_p) = if (pd.Flags & PD_PAGENUMS).0 != 0 {
        let s = (pd.nFromPage.max(1) as usize - 1).min(page_count - 1);
        let e = (pd.nToPage.max(1) as usize - 1).min(page_count - 1);
        if s <= e { (s, e) } else { (e, s) }
    } else {
        (0, page_count - 1)
    };
    Some((pd.hDC.0 as isize, start_p, end_p, pd.nCopies.max(1)))
}

fn is_reduced_motion_enabled() -> bool {
    let mut anim_enabled: BOOL = BOOL(1);
    unsafe {
        let ok = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut anim_enabled as *mut BOOL) as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        ok.is_ok() && !anim_enabled.as_bool()
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Handle WM_NCCALCSIZE before APP_STATE borrow (also runs during CreateWindowExW!)
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
        let orig_top = params.rgrc[0].top;
        let res = DefWindowProcW(hwnd, msg, wparam, lparam);
        let zen = APP_STATE.with(|c| {
            c.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|a| a.ui.zen_mode))
                .unwrap_or(false)
        });
        if zen {
            params.rgrc[0].top = orig_top;
        } else if IsZoomed(hwnd).as_bool() {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let top_inset = GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            params.rgrc[0].top = orig_top + top_inset;
        } else {
            params.rgrc[0].top = orig_top;
        }
        return res;
    }

    if msg == WM_NCHITTEST {
        let def = DefWindowProcW(hwnd, msg, wparam, lparam);
        if def.0 != HTCLIENT as isize {
            return def;
        }
        let mut pt = POINT {
            x: loword_i16(lparam.0 as usize) as i32,
            y: hiword_i16(lparam.0 as usize) as i32,
        };
        let _ = ScreenToClient(hwnd, &mut pt);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);

        let custom_hit = APP_STATE.with(|c| {
            let Ok(guard) = c.try_borrow() else {
                return None;
            };
            let app = guard.as_deref()?;
            if app.ui.zen_mode {
                return None;
            }
            let zoomed = IsZoomed(hwnd).as_bool();
            let top_resize_px = (5.0 * app.renderer.dpi_scale).round() as i32;
            let corner_px = (10.0 * app.renderer.dpi_scale).round() as i32;
            if !zoomed && pt.y >= 0 && pt.y < top_resize_px {
                if pt.x < corner_px {
                    return Some(LRESULT(HTTOPLEFT as isize));
                }
                if pt.x > rc.right - corner_px {
                    return Some(LRESULT(HTTOPRIGHT as isize));
                }
                return Some(LRESULT(HTTOP as isize));
            }
            let dpi_inv = 1.0 / app.renderer.dpi_scale;
            let mx = pt.x as f32 * dpi_inv;
            let my = pt.y as f32 * dpi_inv;
            if my >= 0.0 && my < TOP_BAR_HEIGHT && app.ui.hit_test(mx, my).is_none() {
                return Some(LRESULT(HTCAPTION as isize));
            }
            None
        });
        if let Some(hit) = custom_hit {
            return hit;
        }
        return def;
    }

    let handled = APP_STATE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(app) = guard.as_deref_mut() else {
            return None;
        };

        let dpi_inv = 1.0 / app.renderer.dpi_scale;
        let top_h = if app.ui.zen_mode { 0.0 } else { TOP_BAR_HEIGHT };

        match msg {
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_PAINT => {
                app.needs_redraw = true;
                return None;
            }
            WM_APP_PDF_EVENT => {
                app.process_pdf_events();
                return Some(LRESULT(0));
            }
            WM_APP_DM_WAKEUP => {
                let now = app.clock.now_s();
                if let Some(ref mut dm) = app.direct_manip {
                    dm.on_wakeup_message(now);
                }
                app.mark_activity();
                return Some(LRESULT(0));
            }
            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) != 0;
                if active {
                    if let Some(ref mut dm) = app.direct_manip {
                        dm.ensure_active(hwnd);
                    }
                    app.refresh_period_s = app.clock.query_refresh_period_s();
                    app.needs_redraw = true;
                } else {
                    app.scroll.key_up = false;
                    app.scroll.key_down = false;
                    app.scroll.key_left = false;
                    app.scroll.key_right = false;
                    app.space_held = false;
                }
                return None;
            }
            WM_SETFOCUS => {
                if let Some(ref mut dm) = app.direct_manip {
                    dm.ensure_active(hwnd);
                }
                return None;
            }
            WM_SIZE => {
                let w = (lparam.0 & 0xFFFF) as u32;
                let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                if wparam.0 == SIZE_MINIMIZED as usize || w == 0 || h == 0 {
                    app.renderer.cache.purge_all_crisp();
                    app.pending_tiles.clear();
                    app.pdf_worker.trim_caches(None);
                    app.renderer.trim_gpu_memory();
                    app.force_plan_refresh = true;
                    unsafe {
                        let _ = SetProcessWorkingSetSizeEx(
                            GetCurrentProcess(),
                            usize::MAX,
                            usize::MAX,
                            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
                        );
                    }
                    return Some(LRESULT(0));
                }
                if w > 0 && h > 0 {
                    let dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
                    let _ = app.renderer.resize(w, h, dpi);
                    if let Some(ref mut dm) = app.direct_manip {
                        dm.resize(w as i32, h as i32);
                    }
                    app.refresh_period_s = app.clock.query_refresh_period_s();
                    app.update_bounds();
                    app.needs_redraw = true;
                    app.force_plan_refresh = true;
                }
                return Some(LRESULT(0));
            }
            WM_DPICHANGED => {
                let new_dpi = ((wparam.0 & 0xFFFF) as f32 / 96.0).max(1.0);
                let suggested = *(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOOWNERZORDER,
                );
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let rw = (rc.right - rc.left).max(1) as u32;
                let rh = (rc.bottom - rc.top).max(1) as u32;
                let _ = app.renderer.resize(rw, rh, new_dpi);
                if let Some(ref mut dm) = app.direct_manip {
                    dm.resize(rw as i32, rh as i32);
                }
                app.refresh_period_s = app.clock.query_refresh_period_s();
                app.force_plan_refresh = true;
                app.mark_activity();
                return Some(LRESULT(0));
            }
            DM_POINTERHITTEST => {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let _ = ScreenToClient(hwnd, &mut pt);
                let mx = pt.x as f32 * dpi_inv;
                let my = pt.y as f32 * dpi_inv;
                app.cursor_dips = (mx, my);

                // Let Outline sidebar keep normal WM_MOUSEWHEEL scrolling when hovered
                if let Some(sb) = app.ui.sidebar_rect {
                    if mx >= sb.left && mx <= sb.right && my >= sb.top && my <= sb.bottom {
                        return None;
                    }
                }
                let pointer_id = (wparam.0 & 0xFFFF) as u32;
                let now = app.clock.now_s();
                if let Some(ref mut dm) = app.direct_manip {
                    if dm.on_pointer_hit_test(hwnd, pointer_id, now) {
                        // CRITICAL: Wake loop immediately so we never go back to WaitMessage()
                        // while DirectManipulation transitions READY -> RUNNING!
                        app.mark_activity();
                    }
                }
                return Some(LRESULT(0));
            }
            WM_MOUSEWHEEL => {
                let delta = hiword_i16(wparam.0);
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let _ = ScreenToClient(hwnd, &mut pt);
                let mx = pt.x as f32 * dpi_inv;
                let my = pt.y as f32 * dpi_inv;
                app.cursor_dips = (mx, my);

                // Recently Opened grid scrolling when Home view is active
                if app.home_open || app.tabs.is_empty() {
                    if app.ui.recent_menu.is_some() {
                        app.ui.recent_menu = None;
                    }
                    if let Some(hr) = app.ui.home_rect {
                        if mx >= hr.left && mx <= hr.right && my >= hr.top && my <= hr.bottom {
                            let step = -(delta as f32 / 120.0) * 84.0;
                            app.ui.home_scroll_y =
                                (app.ui.home_scroll_y + step).clamp(0.0, app.ui.home_max_scroll_y);
                            app.needs_redraw = true;
                            return Some(LRESULT(0));
                        }
                    }
                }

                // Independent Outline sidebar scrolling when cursor hovers over sidebar
                if let Some(sb) = app.ui.sidebar_rect {
                    if mx >= sb.left && mx <= sb.right && my >= sb.top && my <= sb.bottom {
                        let step = -(delta as f32 / 120.0) * 72.0;
                        app.ui.sidebar_scroll_y =
                            (app.ui.sidebar_scroll_y + step).clamp(0.0, app.ui.sidebar_max_scroll_y);
                        app.needs_redraw = true;
                        return Some(LRESULT(0));
                    }
                }

                let sb_w = app.ui.effective_sidebar_w();
                if is_key_down(VK_CONTROL) {
                    if let Some(tab) = app.active_tab_mut() {
                        tab.pre_fit_zoom = None;
                    }
                    app.scroll.on_zoom_wheel(
                        delta,
                        (mx - sb_w).max(0.0) as f64,
                        (my - top_h).max(0.0) as f64,
                    );
                } else {
                    let horizontal = is_key_down(VK_SHIFT);
                    let now = app.clock.now_s();
                    app.update_bounds();
                    app.scroll.on_wheel(delta, horizontal, now);
                }
                app.mark_activity();
                return Some(LRESULT(0));
            }
            WM_MOUSEHWHEEL => {
                let delta = hiword_i16(wparam.0);
                let now = app.clock.now_s();
                app.update_bounds();
                app.scroll.on_wheel(delta, true, now);
                app.mark_activity();
                return Some(LRESULT(0));
            }
            WM_MBUTTONDOWN => {
                let mx = loword_i16(lparam.0 as usize) as f32 * dpi_inv;
                let my = hiword_i16(lparam.0 as usize) as f32 * dpi_inv;
                app.cursor_dips = (mx, my);

                // Middle-click on any tab closes it cleanly (like Chrome / SumatraPDF)
                if let Some(UiAction::SelectTab(idx) | UiAction::CloseTab(idx)) =
                    app.ui.hit_test(mx, my)
                {
                    app.close_tab(idx);
                    return Some(LRESULT(0));
                }

                SetCapture(hwnd);
                app.scroll.begin_pan(mx as f64, my as f64, app.clock.now_s());
                app.mark_activity();
                return Some(LRESULT(0));
            }
            WM_MBUTTONUP => {
                let _ = ReleaseCapture();
                app.scroll.end_pan(app.clock.now_s());
                app.mark_activity();
                return Some(LRESULT(0));
            }
            WM_RBUTTONDOWN => {
                let mx = loword_i16(lparam.0 as usize) as f32 * dpi_inv;
                let my = hiword_i16(lparam.0 as usize) as f32 * dpi_inv;
                app.cursor_dips = (mx, my);
                if app.home_open || app.tabs.is_empty() {
                    return Some(LRESULT(0));
                }
                return None;
            }
            WM_RBUTTONUP => {
                let mx = loword_i16(lparam.0 as usize) as f32 * dpi_inv;
                let my = hiword_i16(lparam.0 as usize) as f32 * dpi_inv;
                app.cursor_dips = (mx, my);
                if app.home_open || app.tabs.is_empty() {
                    // Temporarily ignore menu overlay targets so right-clicking another card opens its menu directly
                    let card_hit = app
                        .ui
                        .hit_targets
                        .iter()
                        .rev()
                        .find(|t| {
                            matches!(t.action, UiAction::OpenRecent(_))
                                && mx >= t.rect.left
                                && mx <= t.rect.right
                                && my >= t.rect.top
                                && my <= t.rect.bottom
                        })
                        .map(|t| t.action);
                    if let Some(UiAction::OpenRecent(idx)) = card_hit {
                        app.ui.theme_menu_open = false;
                        app.ui.tuning_open = false;
                        app.ui.recent_menu = Some(RecentContextMenu { index: idx, x: mx, y: my });
                        app.needs_redraw = true;
                    } else if app.ui.recent_menu.take().is_some() {
                        app.needs_redraw = true;
                    }
                    return Some(LRESULT(0));
                }
                return None;
            }
            WM_LBUTTONDOWN => {
                let mx = loword_i16(lparam.0 as usize) as f32 * dpi_inv;
                let my = hiword_i16(lparam.0 as usize) as f32 * dpi_inv;
                app.cursor_dips = (mx, my);

                // Dismiss Recent context menu when clicking outside it (without triggering card underneath)
                if app.ui.recent_menu.is_some() {
                    let inside_recent_menu = app.ui.recent_menu_rect.is_some_and(|r| {
                        mx >= r.left && mx <= r.right && my >= r.top && my <= r.bottom
                    });
                    if !inside_recent_menu {
                        app.ui.recent_menu = None;
                        app.needs_redraw = true;
                        return Some(LRESULT(0));
                    }
                }

                if let Some(action) = app.ui.hit_test(mx, my) {
                    match action {
                        UiAction::SliderSmoothness
                        | UiAction::SliderWheelSpeed
                        | UiAction::SliderTouchpadGain => {
                            app.active_slider = Some(action);
                            SetCapture(hwnd);
                            app.update_slider_from_x(action, mx);
                        }
                        _ => {
                            app.ui.pressed_action = Some(action);
                            app.needs_redraw = true;
                        }
                    }
                    return Some(LRESULT(0));
                }

                let inside_theme_pop = app.ui.theme_popover_rect.is_some_and(|r| {
                    mx >= r.left && mx <= r.right && my >= r.top && my <= r.bottom
                });
                let inside_tuning_pop = app.ui.tuning_popover_rect.is_some_and(|r| {
                    mx >= r.left && mx <= r.right && my >= r.top && my <= r.bottom
                });
                if inside_theme_pop || inside_tuning_pop {
                    return Some(LRESULT(0));
                }

                if app.ui.theme_menu_open || app.ui.tuning_open {
                    app.ui.theme_menu_open = false;
                    app.ui.tuning_open = false;
                    app.needs_redraw = true;
                }

                // Liquid smooth overlay scrollbar scrubbing
                if let (Some(track), Some(thumb)) =
                    (app.ui.scrollbar_track_rect, app.ui.scrollbar_thumb_rect)
                {
                    if mx >= track.left
                        && mx <= track.right
                        && my >= track.top
                        && my <= track.bottom
                    {
                        app.ui.scrollbar_dragging = true;
                        SetCapture(hwnd);
                        if my >= thumb.top && my <= thumb.bottom {
                            app.scrollbar_drag_offset = my - thumb.top;
                        } else {
                            app.scrollbar_drag_offset = (thumb.bottom - thumb.top) * 0.5;
                            let span =
                                ((track.bottom - track.top) - (thumb.bottom - thumb.top)).max(1.0);
                            let frac = ((my - track.top - app.scrollbar_drag_offset) / span)
                                .clamp(0.0, 1.0);
                            app.scroll
                                .scroll_to_y_scrub(frac as f64 * app.scroll.max_y);
                        }
                        app.mark_activity();
                        return Some(LRESULT(0));
                    }
                }

                if app.space_held {
                    SetCapture(hwnd);
                    app.scroll.begin_pan(mx as f64, my as f64, app.clock.now_s());
                    app.mark_activity();
                    return Some(LRESULT(0));
                }

                // Clicking outside an open note popover saves & dismisses it smoothly
                let inside_popover = app.ui.popover_rect.is_some_and(|r| {
                    mx >= r.left && mx <= r.right && my >= r.top && my <= r.bottom
                });
                if inside_popover {
                    return Some(LRESULT(0));
                }
                if app.is_popover_focused() {
                    app.commit_popover(true);
                }

                // Sticky Note placement mode (N)
                if app.ui.note_place_mode {
                    if let Some((page_index, norm)) = app.page_pos_at_dips(mx, my) {
                        app.ui.note_place_mode = false;
                        app.ui.toast_message = None;
                        app.ui.toast_alpha = 0.0;
                        if let Some(doc_id) = app.active_doc().map(|d| d.doc_id) {
                            let color_rgb = HIGHLIGHT_SWATCHES[app.last_highlight_idx].1;
                            app.pdf_worker.send_annot_command(AnnotCommand::CreateStickyNote {
                                doc_id,
                                page_index,
                                norm,
                                color_rgb,
                                contents: String::new(),
                            });
                        }
                        app.needs_redraw = true;
                        return Some(LRESULT(0));
                    }
                }

                // Dragging start/end circular selection handles adjusts current selection
                if let Some((page_index, anchor_norm)) = app.hit_test_selection_handle(mx, my) {
                    app.sel_drag = Some(SelectionDrag {
                        page_index,
                        start_dips: (mx, my),
                        start_norm: anchor_norm,
                        active: true,
                    });
                    SetCapture(hwnd);
                    return Some(LRESULT(0));
                }

                // Start potential text selection drag on document page
                if let Some((page_index, norm)) = app.page_pos_at_dips(mx, my) {
                    app.sel_drag = Some(SelectionDrag {
                        page_index,
                        start_dips: (mx, my),
                        start_norm: norm,
                        active: false,
                    });
                    SetCapture(hwnd);
                    return Some(LRESULT(0));
                }

                // Clicked blank canvas margin -> clear active selection
                if let Some(tab) = app.active_tab_mut() {
                    if tab.selection.take().is_some() {
                        app.needs_redraw = true;
                    }
                }
                return Some(LRESULT(0));
            }
            WM_LBUTTONDBLCLK => {
                let mx = loword_i16(lparam.0 as usize) as f32 * dpi_inv;
                let my = hiword_i16(lparam.0 as usize) as f32 * dpi_inv;
                app.cursor_dips = (mx, my);
                if let Some(action) = app.ui.hit_test(mx, my) {
                    match action {
                        UiAction::SliderSmoothness
                        | UiAction::SliderWheelSpeed
                        | UiAction::SliderTouchpadGain => {
                            app.active_slider = Some(action);
                            SetCapture(hwnd);
                            app.update_slider_from_x(action, mx);
                        }
                        _ => {
                            app.ui.pressed_action = Some(action);
                            app.needs_redraw = true;
                        }
                    }
                    return Some(LRESULT(0));
                }
                if my < top_h {
                    return Some(LRESULT(0));
                }
                let inside_popover = app.ui.popover_rect.is_some_and(|r| {
                    mx >= r.left && mx <= r.right && my >= r.top && my <= r.bottom
                });
                if inside_popover {
                    return Some(LRESULT(0));
                }
                if app.is_popover_focused() {
                    app.commit_popover(true);
                }
                if let Some((page_index, norm)) = app.page_pos_at_dips(mx, my) {
                    if let Some(doc_id) = app.active_doc().map(|d| d.doc_id) {
                        let gen = app
                            .pdf_worker
                            .request_word_selection(doc_id, page_index, norm);
                        if let Some(tab) = app.active_tab_mut() {
                            tab.sel_gen = gen;
                        }
                    }
                }
                return Some(LRESULT(0));
            }
            WM_LBUTTONUP => {
                let mx = loword_i16(lparam.0 as usize) as f32 * dpi_inv;
                let my = hiword_i16(lparam.0 as usize) as f32 * dpi_inv;
                app.cursor_dips = (mx, my);

                if app.active_slider.take().is_some() {
                    let _ = ReleaseCapture();
                    app.needs_redraw = true;
                    return Some(LRESULT(0));
                }
                if app.ui.scrollbar_dragging {
                    app.ui.scrollbar_dragging = false;
                    let _ = ReleaseCapture();
                    app.needs_redraw = true;
                    return Some(LRESULT(0));
                }
                if app.scroll.is_panning() {
                    let _ = ReleaseCapture();
                    app.scroll.end_pan(app.clock.now_s());
                    app.mark_activity();
                    return Some(LRESULT(0));
                }
                if let Some(drag) = app.sel_drag.take() {
                    let _ = ReleaseCapture();
                    if drag.active {
                        // Selection drag finished -> Floating Mini-Bar now renders cleanly above selection!
                        app.needs_redraw = true;
                    } else {
                        // Clean click (not a drag): clear selection or open clicked highlight/note popover
                        if let Some(tab) = app.active_tab_mut() {
                            tab.selection = None;
                        }
                        if let Some((pi, ai)) = app.hit_test_annotation_at(mx, my) {
                            app.open_popover_for(pi, ai);
                        } else if let Some((pi, (nx, ny))) = app.page_pos_at_dips(mx, my) {
                            if let Some(doc) = app.active_doc() {
                                if doc.epub.is_none() {
                                    app.pdf_worker.query_link_at(doc.doc_id, pi, nx, ny);
                                }
                            }
                        }
                        app.needs_redraw = true;
                    }
                    return Some(LRESULT(0));
                }
                if let Some(pressed) = app.ui.pressed_action.take() {
                    let hovered = app.ui.hit_test(mx, my);
                    app.needs_redraw = true;
                    if hovered == Some(pressed) {
                        app.handle_ui_action(pressed);
                    }
                }
                return Some(LRESULT(0));
            }
            WM_MOUSEMOVE => {
                let mx = loword_i16(lparam.0 as usize) as f32 * dpi_inv;
                let my = hiword_i16(lparam.0 as usize) as f32 * dpi_inv;
                app.cursor_dips = (mx, my);

                if let Some(slider) = app.active_slider {
                    app.update_slider_from_x(slider, mx);
                    return Some(LRESULT(0));
                }
                if app.ui.scrollbar_dragging {
                    if let (Some(track), Some(thumb)) =
                        (app.ui.scrollbar_track_rect, app.ui.scrollbar_thumb_rect)
                    {
                        let thumb_h = thumb.bottom - thumb.top;
                        let span = ((track.bottom - track.top) - thumb_h).max(1.0);
                        let frac = ((my - track.top - app.scrollbar_drag_offset) / span)
                            .clamp(0.0, 1.0);
                        app.scroll
                            .scroll_to_y_scrub(frac as f64 * app.scroll.max_y);
                        app.mark_activity();
                    }
                    return Some(LRESULT(0));
                }
                if app.scroll.is_panning() {
                    app.scroll.update_pan(mx as f64, my as f64, app.clock.now_s());
                    app.mark_activity();
                    return Some(LRESULT(0));
                }
                if let Some(mut drag) = app.sel_drag {
                    let dist = (mx - drag.start_dips.0).hypot(my - drag.start_dips.1);
                    if drag.active || dist >= 3.5 {
                        drag.active = true;
                        app.sel_drag = Some(drag);
                        if let (Some(doc_id), Some(end_norm)) = (
                            app.active_doc().map(|d| d.doc_id),
                            app.norm_on_page_at_dips(drag.page_index, mx, my),
                        ) {
                            let gen = app.pdf_worker.request_selection_range(
                                doc_id,
                                drag.page_index,
                                drag.start_norm,
                                end_norm,
                            );
                            if let Some(tab) = app.active_tab_mut() {
                                tab.sel_gen = gen;
                            }
                        }
                    }
                    return Some(LRESULT(0));
                }

                let (_, vh) = app.renderer.viewport_dips();
                if app.active_doc().is_some() && my >= vh - 68.0 {
                    app.last_activity_s = app.clock.now_s();
                    if app.ui.status_pill_alpha < 0.99 {
                        app.ui.status_pill_alpha = 1.0;
                        app.needs_redraw = true;
                    }
                }
                let new_hover = app.ui.hit_test(mx, my);
                let new_sb_hover = app.ui.scrollbar_track_rect.is_some_and(|t| {
                    mx >= t.left && mx <= t.right && my >= t.top && my <= t.bottom
                });
                if new_hover != app.ui.hovered_action || new_sb_hover != app.ui.scrollbar_hover {
                    app.ui.hovered_action = new_hover;
                    app.ui.scrollbar_hover = new_sb_hover;
                    app.needs_redraw = true;
                }
                return Some(LRESULT(0));
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == 1 {
                    let (mx, my) = app.cursor_dips;
                    let on_page = app.ui.hovered_action.is_none()
                        && !app.ui.scrollbar_hover
                        && app.page_pos_at_dips(mx, my).is_some();
                    let cursor_id = if app.scroll.is_panning() || app.space_held {
                        IDC_SIZEALL
                    } else if app.ui.note_place_mode && on_page {
                        IDC_CROSS
                    } else if matches!(
                        app.ui.hovered_action,
                        Some(UiAction::SearchInputFocus | UiAction::PopoverInputFocus)
                    ) {
                        IDC_IBEAM
                    } else if app.ui.hovered_action.is_some() || app.ui.scrollbar_hover {
                        IDC_HAND
                    } else if on_page {
                        IDC_IBEAM
                    } else {
                        IDC_ARROW
                    };
                    if let Ok(cur) = LoadCursorW(None, cursor_id) {
                        SetCursor(cur);
                        return Some(LRESULT(1));
                    }
                }
                return None;
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut c_void);
                let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None);
                    if len > 0 {
                        let mut buf = vec![0u16; (len + 1) as usize];
                        DragQueryFileW(hdrop, i, Some(&mut buf));
                        let s = String::from_utf16_lossy(&buf[..len as usize]);
                        app.open_pdf_path(PathBuf::from(s), i + 1 == count);
                    }
                }
                DragFinish(hdrop);
                return Some(LRESULT(0));
            }
            WM_COPYDATA => {
                let cds = &*(lparam.0 as *const COPYDATASTRUCT);
                if cds.dwData == ATOMPDF_COPYDATA_OPEN_PDF && !cds.lpData.is_null() && cds.cbData > 0
                {
                    let slice =
                        std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Ok(text) = std::str::from_utf8(slice) {
                        let paths: Vec<PathBuf> = text
                            .split('\0')
                            .filter(|s| !s.is_empty())
                            .map(PathBuf::from)
                            .filter(|p| p.exists())
                            .collect();
                        let last = paths.len().saturating_sub(1);
                        for (i, path) in paths.into_iter().enumerate() {
                            app.open_pdf_path(path, i == last);
                        }
                    }
                    return Some(LRESULT(1));
                }
                return Some(LRESULT(0));
            }
            WM_CHAR => {
                let unit = (wparam.0 & 0xFFFF) as u16;
                if (0xD800..=0xDBFF).contains(&unit) {
                    app.high_surrogate = Some(unit);
                    return Some(LRESULT(0));
                }
                let ch_opt = if (0xDC00..=0xDFFF).contains(&unit) {
                    app.high_surrogate.take().and_then(|hi| {
                        let cp = 0x10000
                            + (((hi as u32 - 0xD800) << 10) | (unit as u32 - 0xDC00));
                        char::from_u32(cp)
                    })
                } else {
                    app.high_surrogate = None;
                    char::from_u32(unit as u32)
                };

                if app.is_popover_focused() {
                    if let Some(ch) = ch_opt {
                        if !ch.is_control() {
                            if let Some(tab) = app.active_tab_mut() {
                                if let Some(ref mut pop) = tab.popover {
                                    if pop.text.chars().count() < 2000 {
                                        pop.text.push(ch);
                                    }
                                }
                            }
                            app.needs_redraw = true;
                        }
                    }
                    return Some(LRESULT(0));
                }

                if app.is_search_focused() {
                    if let Some(ch) = ch_opt {
                        if !ch.is_control() {
                            if let Some(tab) = app.active_tab_mut() {
                                if tab.search_query.chars().count() < 128 {
                                    tab.search_query.push(ch);
                                }
                            }
                            app.trigger_search();
                        }
                    }
                    return Some(LRESULT(0));
                }
                return Some(LRESULT(0));
            }
            WM_KEYDOWN => {
                let vk = VIRTUAL_KEY(wparam.0 as u16);
                let ctrl = is_key_down(VK_CONTROL);
                let shift = is_key_down(VK_SHIFT);
                let popover_focus = app.is_popover_focused();
                let searching_focus = app.is_search_focused();

                // Dedicated inline Note Popover editing keys (full Unicode + multiline + Ctrl+V + Esc)
                if popover_focus {
                    match vk {
                        VK_ESCAPE => {
                            app.commit_popover(true);
                            return Some(LRESULT(0));
                        }
                        VK_RETURN => {
                            if ctrl {
                                app.commit_popover(true);
                            } else {
                                if let Some(tab) = app.active_tab_mut() {
                                    if let Some(ref mut pop) = tab.popover {
                                        if pop.text.chars().count() < 2000 {
                                            pop.text.push('\n');
                                        }
                                    }
                                }
                                app.needs_redraw = true;
                            }
                            return Some(LRESULT(0));
                        }
                        VK_BACK => {
                            if let Some(tab) = app.active_tab_mut() {
                                if let Some(ref mut pop) = tab.popover {
                                    if ctrl {
                                        while pop.text.ends_with(' ') {
                                            pop.text.pop();
                                        }
                                        while let Some(c) = pop.text.chars().last() {
                                            if c == ' ' || c == '\n' {
                                                break;
                                            }
                                            pop.text.pop();
                                        }
                                    } else {
                                        pop.text.pop();
                                    }
                                }
                            }
                            app.needs_redraw = true;
                            return Some(LRESULT(0));
                        }
                        _ if ctrl && (wparam.0 as u8 as char) == 'V' => {
                            if let Some(clip) = read_clipboard_text(hwnd) {
                                let clean: String = clip
                                    .replace("\r\n", "\n")
                                    .replace('\r', "\n")
                                    .chars()
                                    .filter(|&c| c == '\n' || !c.is_control())
                                    .take(2000)
                                    .collect();
                                if !clean.is_empty() {
                                    if let Some(tab) = app.active_tab_mut() {
                                        if let Some(ref mut pop) = tab.popover {
                                            let rem = 2000usize.saturating_sub(pop.text.chars().count());
                                            for c in clean.chars().take(rem) {
                                                pop.text.push(c);
                                            }
                                        }
                                    }
                                    app.needs_redraw = true;
                                }
                            }
                            return Some(LRESULT(0));
                        }
                        _ if ctrl && (wparam.0 as u8 as char) == 'C' => {
                            let txt = app
                                .active_tab_ref()
                                .and_then(|t| t.popover.as_ref().map(|p| p.text.clone()));
                            if let Some(t) = txt {
                                if !t.is_empty() {
                                    let _ = write_clipboard_text(hwnd, &t);
                                    app.show_toast("Copied note", ToastKind::Info, 1.6);
                                }
                            }
                            return Some(LRESULT(0));
                        }
                        _ if ctrl && (wparam.0 as u8 as char) == 'S' => {
                            app.save_active_tab();
                            return Some(LRESULT(0));
                        }
                        _ if !ctrl => {
                            // Printable keys flow directly to WM_CHAR instead of reader hotkeys
                            return Some(LRESULT(0));
                        }
                        _ => {}
                    }
                }

                // Dedicated search input keys when Ctrl+F bar is open
                if searching_focus {
                    match vk {
                        VK_ESCAPE => {
                            if let Some(tab) = app.active_tab_mut() {
                                tab.search_open = false;
                            }
                            app.needs_redraw = true;
                            return Some(LRESULT(0));
                        }
                        VK_RETURN => {
                            app.step_search_match(!shift);
                            return Some(LRESULT(0));
                        }
                        VK_F3 => {
                            app.step_search_match(!shift);
                            return Some(LRESULT(0));
                        }
                        VK_BACK => {
                            let changed = app.active_tab_mut().is_some_and(|tab| {
                                if ctrl {
                                    let had = !tab.search_query.is_empty();
                                    tab.search_query.clear();
                                    had
                                } else {
                                    tab.search_query.pop().is_some()
                                }
                            });
                            if changed {
                                app.trigger_search();
                            }
                            return Some(LRESULT(0));
                        }
                        _ if ctrl && (wparam.0 as u8 as char) == 'V' => {
                            if let Some(clip) = read_clipboard_text(hwnd) {
                                let clean: String = clip
                                    .chars()
                                    .filter(|c| !c.is_control())
                                    .take(128)
                                    .collect();
                                if !clean.is_empty() {
                                    if let Some(tab) = app.active_tab_mut() {
                                        tab.search_query.push_str(&clean);
                                    }
                                    app.trigger_search();
                                }
                            }
                            return Some(LRESULT(0));
                        }
                        _ if ctrl && (wparam.0 as u8 as char) == 'F' => {
                            // Clear query quickly on second Ctrl+F or stay focused
                            return Some(LRESULT(0));
                        }
                        _ if !ctrl => {
                            // Let printable keys fall through to WM_CHAR instead of triggering reading hotkeys (J/K/T/I)
                            if matches!(
                                vk,
                                VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT
                            ) {
                                // Still allow scrolling PDF with arrow/PgUp/PgDn while searching!
                            } else {
                                return Some(LRESULT(0));
                            }
                        }
                        _ => {}
                    }
                }

                let (_, ch_dips) = app.canvas_size_dips();
                let page_jump = (ch_dips * 0.88).max(160.0) as f64;

                match vk {
                    VK_UP => {
                        app.scroll.key_up = true;
                        app.mark_activity();
                    }
                    VK_DOWN => {
                        app.scroll.key_down = true;
                        app.mark_activity();
                    }
                    VK_LEFT => {
                        app.scroll.key_left = true;
                        app.mark_activity();
                    }
                    VK_RIGHT => {
                        app.scroll.key_right = true;
                        app.mark_activity();
                    }
                    VK_SPACE if !searching_focus => {
                        if (lparam.0 & (1 << 30)) == 0 {
                            app.space_held = true;
                        }
                    }
                    VK_NEXT => {
                        app.scroll.scroll_by_smooth(0.0, page_jump);
                        app.mark_activity();
                    }
                    VK_PRIOR => {
                        app.scroll.scroll_by_smooth(0.0, -page_jump);
                        app.mark_activity();
                    }
                    VK_HOME => {
                        app.scroll.scroll_to_y_smooth(0.0);
                        app.mark_activity();
                    }
                    VK_END => {
                        let max_y = app.scroll.max_y;
                        app.scroll.scroll_to_y_smooth(max_y);
                        app.mark_activity();
                    }
                    VK_TAB if ctrl && app.tabs.len() > 1 => {
                        let n = app.tabs.len();
                        let next = if shift {
                            (app.active_tab + n - 1) % n
                        } else {
                            (app.active_tab + 1) % n
                        };
                        app.switch_tab(next);
                    }
                    VK_F11 => app.request_toggle_zen_mode(),
                    VK_F12 => app.handle_ui_action(UiAction::ToggleOutline),
                    VK_F5 => app.reload_active_tab(),
                    VK_F3 => {
                        app.ui.show_fps = !app.ui.show_fps;
                        app.mark_activity();
                    }
                    VK_ESCAPE => {
                        if app.ui.recent_menu.take().is_some() {
                            app.needs_redraw = true;
                        } else if app.pending_close_confirm.is_some() {
                            app.pending_close_confirm = None;
                            app.close_after_save = None;
                            app.needs_redraw = true;
                        } else if app.is_popover_focused() {
                            app.commit_popover(true);
                        } else if app.ui.note_place_mode {
                            app.ui.note_place_mode = false;
                            app.ui.toast_message = None;
                            app.ui.toast_alpha = 0.0;
                            app.needs_redraw = true;
                        } else if app.active_tab_ref().is_some_and(|t| t.selection.is_some()) {
                            if let Some(tab) = app.active_tab_mut() {
                                tab.selection = None;
                            }
                            app.needs_redraw = true;
                        } else if app.ui.theme_menu_open || app.ui.tuning_open {
                            app.ui.theme_menu_open = false;
                            app.ui.tuning_open = false;
                            app.needs_redraw = true;
                        } else if app.ui.zen_mode {
                            app.request_toggle_zen_mode();
                        }
                    }
                    VK_OEM_PLUS if ctrl => app.handle_ui_action(UiAction::ZoomIn),
                    VK_OEM_MINUS if ctrl => app.handle_ui_action(UiAction::ZoomOut),
                    VK_OEM_COMMA if ctrl => app.handle_ui_action(UiAction::ToggleTuningPanel),
                    _ => {
                        let ch = wparam.0 as u8 as char;
                        match (ctrl, ch) {
                            (true, 'O') => app.handle_ui_action(UiAction::OpenFile),
                            (true, 'S') => app.save_active_tab(),
                            (true, 'P') => app.handle_ui_action(UiAction::PrintDocument),
                            (true, 'R') => app.reload_active_tab(),
                            (true, 'T') if shift => app.reopen_closed_tab(),
                            (true, 'C') => app.copy_current_selection(),
                            (true, 'W') => {
                                let idx = app.active_tab;
                                app.close_tab(idx);
                            }
                            (true, 'F') => app.handle_ui_action(UiAction::ToggleSearch),
                            (true, '0') => app.handle_ui_action(UiAction::ZoomReset),
                            (false, 'R') => app.rotate_active_tab(if shift { -1 } else { 1 }),
                            (false, 'V') => app.cycle_layout_mode(),
                            (false, 'H') => {
                                if app.active_tab_ref().is_some_and(|t| t.selection.is_some()) {
                                    let idx = app.last_highlight_idx;
                                    app.highlight_current_selection(idx, false);
                                }
                            }
                            (false, 'N') => {
                                app.handle_ui_action(UiAction::ToggleNotePlaceMode);
                            }
                            (false, 'J') => {
                                app.scroll.key_down = true;
                                app.mark_activity();
                            }
                            (false, 'K') => {
                                app.scroll.key_up = true;
                                app.mark_activity();
                            }
                            (false, '1') => app.fit_page(),
                            (false, '2') => app.fit_width(),
                            (false, 'T') => app.handle_ui_action(UiAction::CycleTheme),
                            _ => {}
                        }
                    }
                }
                return Some(LRESULT(0));
            }
            WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(wparam.0 as u16);
                let alt = (lparam.0 & (1 << 29)) != 0;
                if alt && vk == VK_LEFT {
                    app.nav_go_back();
                    return Some(LRESULT(0));
                }
                if alt && vk == VK_RIGHT {
                    app.nav_go_forward();
                    return Some(LRESULT(0));
                }
            }
            WM_KEYUP => {
                let vk = VIRTUAL_KEY(wparam.0 as u16);
                match vk {
                    VK_UP => app.scroll.key_up = false,
                    VK_DOWN => app.scroll.key_down = false,
                    VK_LEFT => app.scroll.key_left = false,
                    VK_RIGHT => app.scroll.key_right = false,
                    VK_SPACE => {
                        if app.space_held && !app.scroll.is_panning() {
                            let (_, ch_dips) = app.canvas_size_dips();
                            let jump = (ch_dips * 0.85).max(160.0) as f64;
                            let dir = if is_key_down(VK_SHIFT) { -1.0 } else { 1.0 };
                            app.scroll.scroll_by_smooth(0.0, dir * jump);
                            app.mark_activity();
                        }
                        app.space_held = false;
                    }
                    _ => {
                        let ch = wparam.0 as u8 as char;
                        if ch == 'J' {
                            app.scroll.key_down = false;
                        } else if ch == 'K' {
                            app.scroll.key_up = false;
                        }
                    }
                }
                return Some(LRESULT(0));
            }
            WM_CLOSE => {
                app.request_app_close();
                return Some(LRESULT(0));
            }
            WM_DESTROY => {
                if !app.quit_requested {
                    app.finalize_and_quit();
                }
                return Some(LRESULT(0));
            }
            _ => {}
        }
        None
    });

    match handled {
        Some(res) => res,
        None => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn forward_pdfs_to_existing_instance(cli_pdfs: &[PathBuf]) -> bool {
    if cli_pdfs.is_empty() {
        return false;
    }
    let Ok(existing) = (unsafe { FindWindowW(w!("AtomPDFMainWindowClass"), None) }) else {
        return false;
    };
    if existing.is_invalid() {
        return false;
    }
    let payload: String = cli_pdfs
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\0");
    let bytes = payload.as_bytes();
    let cds = COPYDATASTRUCT {
        dwData: ATOMPDF_COPYDATA_OPEN_PDF,
        cbData: bytes.len() as u32,
        lpData: bytes.as_ptr() as *mut c_void,
    };
    unsafe {
        if IsIconic(existing).as_bool() {
            let _ = ShowWindow(existing, SW_RESTORE);
        }
        let _ = SetForegroundWindow(existing);
        let res = SendMessageW(
            existing,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
        );
        res.0 != 0
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let cli_pdfs: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect();

    if forward_pdfs_to_existing_instance(&cli_pdfs) {
        return;
    }

    let saved_session = SavedSession::load();

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("AtomPDFMainWindowClass");
        let icon_res = PCWSTR(1usize as *const u16);
        let hicon_big = LoadImageW(
            hinstance,
            icon_res,
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or_default();
        let hicon_small = LoadImageW(
            hinstance,
            icon_res,
            IMAGE_ICON,
            GetSystemMetricsForDpi(SM_CXSMICON, 96),
            GetSystemMetricsForDpi(SM_CYSMICON, 96),
            LR_SHARED,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or(hicon_big);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hIcon: hicon_big,
            hIconSm: hicon_small,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        // Generous default size scaled nicely for 2.5K/1080p desktop reading
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            class_name,
            w!("AtomPDF"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1440,
            960,
            None,
            None,
            hinstance,
            None,
        )
        .expect("CreateWindowExW failed");

        // Load exact HiDPI icon sizes for the window's actual monitor DPI (Taskbar & Alt+Tab)
        let win_dpi = GetDpiForWindow(hwnd).max(96);
        let big_dpi = LoadImageW(
            hinstance,
            icon_res,
            IMAGE_ICON,
            GetSystemMetricsForDpi(SM_CXICON, win_dpi),
            GetSystemMetricsForDpi(SM_CYICON, win_dpi),
            LR_SHARED,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or(hicon_big);
        let small_dpi = LoadImageW(
            hinstance,
            icon_res,
            IMAGE_ICON,
            GetSystemMetricsForDpi(SM_CXSMICON, win_dpi),
            GetSystemMetricsForDpi(SM_CYSMICON, win_dpi),
            LR_SHARED,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or(hicon_small);
        if !big_dpi.is_invalid() {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(big_dpi.0 as isize));
        }
        if !small_dpi.is_invalid() {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(small_dpi.0 as isize));
        }

        // Preserve Windows 11 rounded corners & drop shadow with integrated 28 DIP tab chrome
        let margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 1,
            cyBottomHeight: 0,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        );

        DragAcceptFiles(hwnd, true);
        hwnd
    };

    let (w_px, h_px, dpi_scale) = unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
        (
            (rc.right - rc.left).max(1) as u32,
            (rc.bottom - rc.top).max(1) as u32,
            dpi.max(1.0),
        )
    };

    let renderer = Renderer::new(hwnd, w_px, h_px, dpi_scale).expect("GPU Renderer init failed");
    let waitable_handle = renderer.waitable_handle();
    // Consume the initial DXGI frame-latency semaphore token (count 1 -> 0) so every
    // subsequent Present(1) matches 1-to-1 with exactly one WaitForSingleObject!
    unsafe {
        let _ = WaitForSingleObject(waitable_handle, 0);
    }
    let pdf_worker = PdfWorker::spawn(hwnd);
    let direct_manip = DirectManipController::try_new(hwnd, w_px as i32, h_px as i32);

    let mut scroll = ScrollEngine::new();
    scroll.params = saved_session.scroll_params;
    if is_reduced_motion_enabled() {
        scroll.set_preset(ScrollPreset::Off);
    }

    let mut ui = UiFrameState::new();
    ui.theme_mode = saved_session.theme;
    ui.page_paper = saved_session.page_paper;
    ui.show_fps = saved_session.show_fps;
    ui.outline_open = saved_session.outline_open;
    ui.sidebar_width_cur = if ui.outline_open { SIDEBAR_WIDTH } else { 0.0 };

    let initial_layout = saved_session.layout_mode;
    let clock = Clock::new();
    let now = clock.now_s();
    let refresh_period_s = clock.query_refresh_period_s();
    let mut app = Box::new(AppState {
        hwnd,
        clock,
        renderer,
        pdf_worker,
        direct_manip,
        scroll,
        ui,
        session: saved_session,
        tabs: Vec::new(),
        active_tab: 0,
        closed_tabs: Vec::new(),
        layout_mode: initial_layout,
        home_open: false,
        requested_thumbs: std::collections::HashSet::new(),
        needs_redraw: true,
        plan_dirty: true,
        force_plan_refresh: true,
        last_plan_sig: None,
        pending_tiles: VecDeque::with_capacity(16),
        refresh_period_s,
        last_activity_s: now,
        last_frame_s: now,
        toast_until_s: 0.0,
        was_idle: true,
        high_surrogate: None,
        space_held: false,
        active_slider: None,
        scrollbar_drag_offset: 0.0,
        sel_drag: None,
        last_highlight_idx: 0,
        pending_close_confirm: None,
        close_after_save: None,
        saved_placement: WINDOWPLACEMENT::default(),
        saved_style: 0,
        cursor_dips: (0.0, 0.0),
        quit_requested: false,
        pending_open_dialog: false,
        pending_print_dialog: false,
        pending_window_title: None,
        pending_zen_toggle: false,
        pending_win_cmd: None,
    });

    app.sync_window_theme();
    if !cli_pdfs.is_empty() {
        let last = cli_pdfs.len() - 1;
        for (i, path) in cli_pdfs.into_iter().enumerate() {
            app.open_pdf_path(path, i == last);
        }
    } else if !app.session.open_tabs.is_empty() {
        let restored: Vec<PathBuf> = app.session.open_tabs.clone();
        let target_active = app.session.active_tab.min(restored.len().saturating_sub(1));
        for (i, path) in restored.into_iter().enumerate() {
            app.open_pdf_path(path, i == target_active);
        }
    }

    APP_STATE.with(|cell| {
        *cell.borrow_mut() = Some(app);
    });

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    let mut msg = MSG::default();
    let mut present_in_flight = false;
    loop {
        let mut quit = false;
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    quit = true;
                    break;
                }
                // Only translate keystrokes into WM_CHAR when an inline text input (Search or Note Popover)
                // is actually focused — prevents hotkey triggers like 'N' from leaking stray chars!
                let should_translate = if msg.message == WM_KEYDOWN || msg.message == WM_KEYUP {
                    APP_STATE.with(|cell| {
                        cell.try_borrow()
                            .ok()
                            .and_then(|g| g.as_ref().map(|a| a.is_popover_focused() || a.is_search_focused()))
                            .unwrap_or(false)
                    })
                } else {
                    true
                };
                if should_translate {
                    let _ = TranslateMessage(&msg);
                }
                DispatchMessageW(&msg);
            }
        }
        if quit {
            break;
        }

        // Execute deferred Win32 operations outside `APP_STATE.borrow_mut()`
        let (pending_title, open_dialog, print_info, zen_toggle, win_cmd) = APP_STATE.with(|cell| {
            let mut guard = cell.borrow_mut();
            let Some(app) = guard.as_deref_mut() else {
                return (None, false, None, false, None);
            };
            let title = app.pending_window_title.take();
            let open = std::mem::take(&mut app.pending_open_dialog);
            let want_print = std::mem::take(&mut app.pending_print_dialog);
            let print = if want_print {
                app.active_doc()
                    .map(|d| (d.doc_id, d.title.clone(), d.pages.len()))
            } else {
                None
            };
            let zen = std::mem::take(&mut app.pending_zen_toggle);
            let wcmd = app.pending_win_cmd.take();
            (title, open, print, zen, wcmd)
        });

        if let Some(title) = pending_title {
            let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
            }
        }
        if let Some(cmd) = win_cmd {
            unsafe {
                match cmd {
                    WinCmd::Minimize => {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    WinCmd::ToggleMaximize => {
                        if IsZoomed(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        } else {
                            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                        }
                    }
                }
            }
        }
        if zen_toggle {
            APP_STATE.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_deref_mut() {
                    app.apply_toggle_zen_mode();
                }
            });
        }
        if open_dialog {
            if let Some(path) = show_open_pdf_dialog(hwnd) {
                APP_STATE.with(|cell| {
                    if let Some(app) = cell.borrow_mut().as_deref_mut() {
                        app.open_pdf_path(path, true);
                    }
                });
            }
        }
        if let Some((doc_id, title, page_count)) = print_info {
            if let Some((hdc_raw, start_page, end_page, copies)) =
                show_print_dialog(hwnd, page_count)
            {
                APP_STATE.with(|cell| {
                    if let Some(app) = cell.borrow_mut().as_deref_mut() {
                        app.pdf_worker.print_document(PrintRequest {
                            doc_id,
                            title: title.clone(),
                            hdc_raw,
                            start_page,
                            end_page,
                            copies,
                        });
                        app.show_toast(format!("Printing {title}..."), ToastKind::Info, 3.0);
                    }
                });
            }
        }

        let (actively_animating, did_present, should_quit) = APP_STATE.with(|cell| {
            let mut guard = cell.borrow_mut();
            let Some(app) = guard.as_deref_mut() else {
                return (false, false, true);
            };
            if app.quit_requested {
                return (false, false, true);
            }
            let presented = app.tick_and_render();
            let pending_more = app.pending_window_title.is_some()
                || app.pending_open_dialog
                || app.pending_print_dialog
                || app.pending_zen_toggle
                || app.pending_win_cmd.is_some();
            (
                app.is_actively_animating() || pending_more,
                presented,
                app.quit_requested,
            )
        });

        if did_present {
            present_in_flight = true;
        }
        if should_quit {
            break;
        }

        unsafe {
            if actively_animating {
                if present_in_flight {
                    // Exact 1-to-1 match with Present(1) -> wakes right on next 120Hz VSync!
                    let _ = WaitForSingleObject(waitable_handle, 16);
                    present_in_flight = false;
                } else {
                    // Actively polling DirectManipulation contact window with no Present in flight:
                    // wake immediately on any input message OR every 8ms (~120Hz) to poll DM.
                    let _ = MsgWaitForMultipleObjectsEx(None, 8, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            } else {
                // Drain final in-flight Present semaphore cleanly before entering 0% CPU idle sleep
                if present_in_flight {
                    let _ = WaitForSingleObject(waitable_handle, 16);
                    present_in_flight = false;
                }
                APP_STATE.with(|cell| {
                    if let Some(app) = cell.borrow_mut().as_deref_mut() {
                        app.was_idle = true;
                    }
                });
                if !PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE).as_bool() {
                    let _ = WaitMessage();
                }
            }
        }
    }

    APP_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });

    unsafe {
        CoUninitialize();
    }
}

const ZOOM_STEPS: &[f64] = &[
    0.25, 0.33, 0.50, 0.67, 0.75, 0.80, 0.90, 1.00, 1.10, 1.25, 1.50, 1.75, 2.00, 2.50, 3.00,
    4.00, 5.00,
];

fn next_zoom_step(cur: f64) -> f64 {
    ZOOM_STEPS
        .iter()
        .copied()
        .find(|&z| z > cur + 0.005)
        .unwrap_or(*ZOOM_STEPS.last().unwrap_or(&5.0))
}

fn prev_zoom_step(cur: f64) -> f64 {
    ZOOM_STEPS
        .iter()
        .rev()
        .copied()
        .find(|&z| z < cur - 0.005)
        .unwrap_or(*ZOOM_STEPS.first().unwrap_or(&0.25))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    #[test]
    fn verify_direct_manipulation_and_dwm_timing() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let hinst = GetModuleHandleW(None).unwrap();
            let cls = w!("AtomPDFDiagTestClass");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                Default::default(),
                cls,
                w!("AtomPDF Diag"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                1440,
                960,
                None,
                None,
                hinst,
                None,
            )
            .expect("CreateWindowExW");

            let clock = Clock::new();
            let refresh_s = clock.query_refresh_period_s();
            let hz = 1.0 / refresh_s;
            println!("DWM refresh: {:.2} Hz ({:.3} ms)", hz, refresh_s * 1000.0);
            assert!(hz >= 30.0 && hz <= 360.0);

            let mut dm = DirectManipController::try_new(hwnd, 1440, 960)
                .expect("DirectManipController::try_new must succeed on Windows 11");
            let m = dm.current_transform().expect("GetContentTransform");
            println!("Initial DM content transform: {:?}", m);
            assert!((m[0] - 1.0).abs() < 1e-3, "scale should be 1.0, got {}", m[0]);
            assert!((m[4] + 500_000.0).abs() < 10.0, "tx should be -500000, got {}", m[4]);
            assert!((m[5] + 500_000.0).abs() < 10.0, "ty should be -500000, got {}", m[5]);

            dm.resize(2560, 1600);
            let m2 = dm.current_transform().expect("GetContentTransform after resize");
            println!("Post-resize DM content transform: {:?}", m2);
            assert!((m2[0] - 1.0).abs() < 1e-3, "scale after resize should stay 1.0, got {}", m2[0]);

            dm.deactivate(hwnd);
            drop(dm);
            let _ = DestroyWindow(hwnd);
            CoUninitialize();
        }
    }

    #[test]
    fn verify_120hz_slow_scroll_and_flick_coasting() {
        let mut s = ScrollEngine::new();
        s.update_bounds(900.0, 50_000.0, 1200.0, 900.0);
        let dt = 1.0 / 120.0;

        // 1. Slow 60Hz alternating DirectManipulation deltas (1.5px every 2nd 120Hz frame)
        // Must produce smooth non-zero movement on EVERY 120Hz frame (zero 0-step stutter!)
        let mut t = 0.0;
        let mut steps = Vec::new();
        for frame in 0..24 {
            if frame % 2 == 0 {
                s.apply_direct_manipulation_delta(0.0, -1.5, 1.0, 600.0, 450.0, false);
            }
            let prev_y = s.y;
            s.step(dt, t);
            steps.push(s.y - prev_y);
            t += dt;
        }
        println!("Slow DM 120Hz steps (frames 6..18): {:?}", &steps[6..18]);
        for &dy in &steps[6..18] {
            assert!(dy > 0.55 && dy < 0.95, "expected silky ~0.75px/frame, got {dy}");
        }

        // 2. Fast sub-notch touchpad flick -> seamless long gradual coasting inertia!
        let mut s2 = ScrollEngine::new();
        s2.update_bounds(900.0, 50_000.0, 1200.0, 900.0);
        let mut t2 = 0.0;
        for _ in 0..5 {
            s2.on_wheel(-45, false, t2);
            s2.step(dt, t2);
            t2 += dt;
        }
        let y_at_release = s2.y;
        let mut coast_frames = 0;
        for _ in 0..360 {
            t2 += dt;
            if !s2.step(dt, t2) {
                break;
            }
            coast_frames += 1;
        }
        let coast_dist = s2.y - y_at_release;
        println!(
            "Fast flick coast: {} frames ({:.2}s), distance={:.1} DIPs",
            coast_frames,
            coast_frames as f64 * dt,
            coast_dist
        );
        assert!(coast_frames >= 120, "expected >=1.0s gradual coast, got {coast_frames} frames");
        assert!(coast_dist > 500.0, "expected substantial smooth glide, got {coast_dist}");
    }

    #[test]
    fn verify_phase3_text_selection_annotations_and_atomic_save_roundtrip() {
        use crate::pdfium_ffi::{AnnotSubtype, PdfiumApi};

        let src_pdf = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample_test.pdf");
        assert!(src_pdf.exists(), "sample_test.pdf must exist for round-trip test");

        let work_pdf = std::env::temp_dir().join("atompdf_phase3_roundtrip_test.pdf");
        let tmp_pdf = {
            let mut os = work_pdf.as_os_str().to_os_string();
            os.push(".atompdf.tmp");
            PathBuf::from(os)
        };
        let _ = std::fs::remove_file(&work_pdf);
        let _ = std::fs::remove_file(&tmp_pdf);
        std::fs::copy(&src_pdf, &work_pdf).expect("copy sample_test.pdf to temp");

        let api = PdfiumApi::load().expect("PdfiumApi::load");
        let doc = api.open_file(&work_pdf).expect("open temp PDF");
        let page = api.load_page(&doc, 0).expect("load page 0");
        let page_size = api.page_size_pt(&doc, 0);
        let tp = api.load_text_page(page).expect("load text page 0");

        // 1. Test drag text selection across top text region
        let sel = api
            .select_text_range(page, tp, 0, (0.08, 0.08), (0.65, 0.22))
            .expect("select_text_range must find text on page 0");
        println!("Selected text ({} rects): {:?}", sel.rects.len(), sel.text);
        assert!(!sel.rects.is_empty());
        assert!(!sel.quad_points_pdf.is_empty());
        assert!(!sel.text.trim().is_empty());

        // 2. Test double-click word selection at center of first rect
        let r0 = sel.rects[0];
        let word_sel = api
            .select_word_at(
                page,
                tp,
                0,
                ((r0.left + r0.right) * 0.5, (r0.top + r0.bottom) * 0.5),
            )
            .expect("select_word_at must find word");
        println!("Double-click word: {:?}", word_sel.text);
        assert!(!word_sel.text.trim().is_empty());

        api.close_text_page(tp);

        // 3. Create Highlight (Mint #86EFAC) + Vietnamese Unicode note
        let hl_note = "Ghi chú tiếng Việt: Đoạn quan trọng!";
        let hl_idx = api
            .create_highlight_annot(page, &sel.quad_points_pdf, sel.bounds_pdf, 0x86EFAC, hl_note)
            .expect("create_highlight_annot");

        // 4. Create Sticky Note (Coral #FDA4AF) + multiline Unicode note
        let sn_note = "Dòng 1: Kiểm tra lưu trực tiếp PDF\nDòng 2: An toàn nguyên tử!";
        let _sn_idx = api
            .create_sticky_note_annot(page, page_size, (0.82, 0.25), 0xFDA4AF, sn_note)
            .expect("create_sticky_note_annot");

        // Verify Highlight actually renders colored pixels onto page bitmap (validates QuadPoints order!)
        let rendered = api
            .render_tile_bgra(page, 600, 800, 0, 0, 600, 800, 0xFFFFFFFF)
            .expect("render_tile_bgra with annotations");
        let sample_x = (((r0.left + r0.right) * 0.5) * 600.0).round() as usize;
        let sample_y = (((r0.top + r0.bottom) * 0.5) * 800.0).round() as usize;
        let mut found_mint_tint = false;
        for dy in -4isize..=4 {
            for dx in -12isize..=12 {
                let px = (sample_x as isize + dx).clamp(0, 599) as usize;
                let py = (sample_y as isize + dy).clamp(0, 799) as usize;
                let off = (py * 600 + px) * 4;
                let (b, g, r) = (rendered[off], rendered[off + 1], rendered[off + 2]);
                // Mint highlight (#86EFAC) has g noticeably higher than r & b!
                if g > r.saturating_add(15) && g > b.saturating_add(8) {
                    found_mint_tint = true;
                    break;
                }
            }
        }
        assert!(
            found_mint_tint,
            "Rendered page must show Mint highlight tint over selected text (QuadPoints order check)"
        );

        // 5. Close page BEFORE saving to verify PDFium keeps /Annots in document dictionary
        api.close_page(page);

        // 6. Save via FPDF_SaveAsCopy -> temp file -> atomic rename
        let bytes_written = api
            .save_document_to_file(&doc, &tmp_pdf)
            .expect("save_document_to_file");
        assert!(bytes_written > 100);
        std::fs::rename(&tmp_pdf, &work_pdf).expect("atomic rename over target PDF");
        api.close_document(doc);

        // 7. Re-open fresh from disk and verify round-trip persistence!
        let doc2 = api.open_file(&work_pdf).expect("reopen saved PDF");
        let page2 = api.load_page(&doc2, 0).expect("load page 0 after reopen");
        let annots = api.extract_page_annotations(page2, 0);
        println!("Reloaded {} annotations: {:?}", annots.len(), annots);

        let hl = annots
            .iter()
            .find(|a| a.subtype == AnnotSubtype::Highlight && a.contents == hl_note)
            .expect("persisted Highlight with Unicode contents must be found");
        assert_eq!(hl.color_rgb, 0x86EFAC, "Highlight color must survive round-trip");
        assert!(!hl.rects.is_empty(), "Highlight QuadPoints must survive round-trip");

        let sn = annots
            .iter()
            .find(|a| a.subtype == AnnotSubtype::StickyNote && a.contents == sn_note)
            .expect("persisted Sticky Note with multiline Unicode contents must be found");
        assert_eq!(sn.color_rgb, 0xFDA4AF, "Sticky Note color must survive round-trip");

        // 8. Test updating color + text + second save + delete
        api.update_annot(page2, hl_idx, Some(0x93C5FD), Some("Đã đổi sang màu Sky"))
            .expect("update_annot");
        let updated_annots = api.extract_page_annotations(page2, 0);
        let hl_upd = updated_annots
            .iter()
            .find(|a| a.annot_index == hl_idx)
            .expect("updated highlight");
        assert_eq!(hl_upd.color_rgb, 0x93C5FD, "Updated highlight color must take effect");
        assert_eq!(hl_upd.contents, "Đã đổi sang màu Sky");

        let bytes2 = api
            .save_document_to_file(&doc2, &tmp_pdf)
            .expect("second save_document_to_file");
        assert!(bytes2 > 100);
        std::fs::rename(&tmp_pdf, &work_pdf).expect("second atomic rename");
        api.close_page(page2);
        api.close_document(doc2);

        let _ = std::fs::remove_file(&work_pdf);
        let _ = std::fs::remove_file(&tmp_pdf);
    }

    #[test]
    fn zoom_steps_snap_cleanly() {
        assert!((next_zoom_step(1.0) - 1.10).abs() < 1e-6);
        assert!((next_zoom_step(1.10) - 1.25).abs() < 1e-6);
        assert!((next_zoom_step(1.25) - 1.50).abs() < 1e-6);
        assert!((next_zoom_step(0.73) - 0.75).abs() < 1e-6);
        assert!((prev_zoom_step(1.0) - 0.90).abs() < 1e-6);
        assert!((prev_zoom_step(1.25) - 1.10).abs() < 1e-6);
        assert!((prev_zoom_step(0.73) - 0.67).abs() < 1e-6);
    }
}
