//! Zero-overhead dynamic FFI bindings to prebuilt `pdfium.dll` (chromium/8206).
//! Supports fast in-memory loading (<=8 MiB), buffered streaming (>8 MiB),
//! single-pass & tiled BGRA rendering, PDF Outline/Bookmarks, and Text Search.

use libloading::{Library, Symbol};
use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_ulong, c_void};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};

pub type FpdfDocument = *mut c_void;
pub type FpdfPage = *mut c_void;
pub type FpdfBitmap = *mut c_void;
pub type FpdfTextPage = *mut c_void;
pub type FpdfSchHandle = *mut c_void;
pub type FpdfBookmark = *mut c_void;
pub type FpdfDest = *mut c_void;
pub type FpdfAction = *mut c_void;
pub type FpdfLink = *mut c_void;
pub type FpdfAnnotation = *mut c_void;
pub type FpdfPageObject = *mut c_void;
pub type FpdfBool = c_int;
pub type FpdfDword = c_ulong;

pub const FPDF_BITMAP_BGRA: c_int = 4;
pub const FPDF_ANNOT: c_int = 0x01;
pub const FPDF_LCD_TEXT: c_int = 0x02;
pub const FPDF_PRINTING: c_int = 0x800;

pub const FPDF_ANNOT_TEXT: c_int = 1;
pub const FPDF_ANNOT_HIGHLIGHT: c_int = 9;
pub const FPDF_ANNOT_FLAG_PRINT: c_int = 1 << 2;
pub const FPDFANNOT_COLORTYPE_COLOR: c_int = 0;

const STREAM_READ_BUF_BYTES: usize = 64 * 1024; // 64 KiB read-ahead window for streamed PDFs

/// Hardware-adaptive memory budgets detected once from physical RAM (`GlobalMemoryStatusEx`).
/// Keeps 4 GB RAM machines lean while letting 8–16 GB+ machines cache aggressively.
#[derive(Debug, Clone, Copy)]
pub struct MemoryProfile {
    pub gpu_cache_budget_bytes: usize,
    pub max_inactive_preview_bytes: usize,
    pub in_memory_threshold_bytes: u64,
    pub max_open_docs: usize,
    pub print_max_side_px: i32,
}

impl MemoryProfile {
    pub fn detect() -> Self {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let total_phys = unsafe {
            if GlobalMemoryStatusEx(&mut status).is_ok() {
                status.ullTotalPhys
            } else {
                8 * 1024 * 1024 * 1024
            }
        };
        const GIB: u64 = 1024 * 1024 * 1024;
        if total_phys <= 5 * GIB {
            // 4 GB RAM low-memory tier
            Self {
                gpu_cache_budget_bytes: 48 * 1024 * 1024,
                max_inactive_preview_bytes: 8 * 1024 * 1024,
                in_memory_threshold_bytes: 2 * 1024 * 1024,
                max_open_docs: 4,
                print_max_side_px: 3800,
            }
        } else if total_phys <= 10 * GIB {
            // 8 GB RAM balanced tier
            Self {
                gpu_cache_budget_bytes: 96 * 1024 * 1024,
                max_inactive_preview_bytes: 12 * 1024 * 1024,
                in_memory_threshold_bytes: 4 * 1024 * 1024,
                max_open_docs: 8,
                print_max_side_px: 4600,
            }
        } else {
            // 16 GB+ RAM high-performance tier
            Self {
                gpu_cache_budget_bytes: 128 * 1024 * 1024,
                max_inactive_preview_bytes: 16 * 1024 * 1024,
                in_memory_threshold_bytes: 8 * 1024 * 1024,
                max_open_docs: 16,
                print_max_side_px: 5200,
            }
        }
    }
}

#[repr(C)]
pub struct FpdfLibraryConfig {
    pub version: c_int,
    pub m_p_user_font_paths: *const *const c_char,
    pub m_p_isolate: *mut c_void,
    pub m_v8_embedder_slot: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsSizeF {
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsRectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsQuadPointsF {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub x3: f32,
    pub y3: f32,
    pub x4: f32,
    pub y4: f32,
}

#[repr(C)]
struct FpdfFileWrite {
    version: c_int,
    write_block: Option<
        unsafe extern "C" fn(
            self_ptr: *mut FpdfFileWrite,
            data: *const c_void,
            size: c_ulong,
        ) -> c_int,
    >,
}

#[repr(C)]
struct CustomFileWrite {
    base: FpdfFileWrite,
    writer: *mut std::io::BufWriter<File>,
    error: Option<String>,
}

#[repr(C)]
pub struct FpdfFileAccess {
    pub m_file_len: c_ulong,
    pub m_get_block: Option<
        unsafe extern "C" fn(
            param: *mut c_void,
            position: c_ulong,
            p_buf: *mut u8,
            size: c_ulong,
        ) -> c_int,
    >,
    pub m_param: *mut c_void,
}

#[derive(Debug, Clone)]
pub enum PdfLinkTarget {
    Page {
        page_index: usize,
        y_frac: Option<f32>,
    },
    Uri(String),
}

#[derive(Debug, Clone)]
pub struct OutlineItem {
    pub title: String,
    pub depth: u8,
    pub page_index: usize,
    /// Optional normalized vertical offset inside page `[0.0 = top .. 1.0 = bottom]`.
    pub y_frac: Option<f32>,
}

/// Normalized rectangle on a PDF page (`0.0..=1.0`, top-left origin, rotation-aware).
#[derive(Debug, Clone, Copy)]
pub struct NormRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Debug, Clone)]
pub struct SearchMatch {
    pub page_index: usize,
    pub rects: Vec<NormRect>,
    /// Normalized vertical center of first rect for smooth scroll centering.
    pub y_frac: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotSubtype {
    Highlight,
    StickyNote,
}

#[derive(Debug, Clone)]
pub struct PdfAnnotation {
    pub page_index: usize,
    pub annot_index: usize,
    pub subtype: AnnotSubtype,
    pub color_rgb: u32,
    #[allow(dead_code)]
    pub alpha: u8,
    pub rects: Vec<NormRect>,
    pub bounds: NormRect,
    pub contents: String,
    #[allow(dead_code)]
    pub author: String,
}

#[derive(Debug, Clone)]
pub struct TextSelectionInfo {
    pub page_index: usize,
    pub rects: Vec<NormRect>,
    pub quad_points_pdf: Vec<[f32; 8]>,
    pub bounds_pdf: [f32; 4],
    pub text: String,
}

type FnInitLibraryWithConfig = unsafe extern "C" fn(*const FpdfLibraryConfig);
type FnDestroyLibrary = unsafe extern "C" fn();
type FnLoadMemDocument64 = unsafe extern "C" fn(*const c_void, usize, *const c_char) -> FpdfDocument;
type FnLoadCustomDocument =
    unsafe extern "C" fn(*mut FpdfFileAccess, *const c_char) -> FpdfDocument;
type FnCloseDocument = unsafe extern "C" fn(FpdfDocument);
type FnGetPageCount = unsafe extern "C" fn(FpdfDocument) -> c_int;
type FnGetPageSizeByIndexF = unsafe extern "C" fn(FpdfDocument, c_int, *mut FsSizeF) -> FpdfBool;
type FnLoadPage = unsafe extern "C" fn(FpdfDocument, c_int) -> FpdfPage;
type FnClosePage = unsafe extern "C" fn(FpdfPage);
type FnPageToDevice = unsafe extern "C" fn(
    FpdfPage,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    f64,
    f64,
    *mut c_int,
    *mut c_int,
) -> FpdfBool;
type FnDeviceToPage = unsafe extern "C" fn(
    FpdfPage,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    *mut f64,
    *mut f64,
) -> FpdfBool;
type FnBitmapCreateEx =
    unsafe extern "C" fn(c_int, c_int, c_int, *mut c_void, c_int) -> FpdfBitmap;
type FnBitmapFillRect =
    unsafe extern "C" fn(FpdfBitmap, c_int, c_int, c_int, c_int, FpdfDword) -> FpdfBool;
type FnBitmapDestroy = unsafe extern "C" fn(FpdfBitmap);
type FnRenderPageBitmap = unsafe extern "C" fn(
    FpdfBitmap,
    FpdfPage,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
);
type FnGetLastError = unsafe extern "C" fn() -> c_ulong;

// Bookmarks / Outline
type FnBookmarkGetFirstChild = unsafe extern "C" fn(FpdfDocument, FpdfBookmark) -> FpdfBookmark;
type FnBookmarkGetNextSibling = unsafe extern "C" fn(FpdfDocument, FpdfBookmark) -> FpdfBookmark;
type FnBookmarkGetTitle = unsafe extern "C" fn(FpdfBookmark, *mut c_void, c_ulong) -> c_ulong;
type FnBookmarkGetDest = unsafe extern "C" fn(FpdfDocument, FpdfBookmark) -> FpdfDest;
type FnBookmarkGetAction = unsafe extern "C" fn(FpdfBookmark) -> FpdfAction;
type FnActionGetDest = unsafe extern "C" fn(FpdfDocument, FpdfAction) -> FpdfDest;
type FnActionGetType = unsafe extern "C" fn(FpdfAction) -> c_ulong;
type FnActionGetUriPath =
    unsafe extern "C" fn(FpdfDocument, FpdfAction, *mut c_void, c_ulong) -> c_ulong;
type FnLinkGetLinkAtPoint = unsafe extern "C" fn(FpdfPage, f64, f64) -> FpdfLink;
type FnLinkGetDest = unsafe extern "C" fn(FpdfDocument, FpdfLink) -> FpdfDest;
type FnLinkGetAction = unsafe extern "C" fn(FpdfLink) -> FpdfAction;
type FnDestGetDestPageIndex = unsafe extern "C" fn(FpdfDocument, FpdfDest) -> c_int;
type FnDestGetLocationInPage = unsafe extern "C" fn(
    FpdfDest,
    *mut FpdfBool,
    *mut FpdfBool,
    *mut FpdfBool,
    *mut f32,
    *mut f32,
    *mut f32,
) -> FpdfBool;

// Text Search
type FnTextLoadPage = unsafe extern "C" fn(FpdfPage) -> FpdfTextPage;
type FnTextClosePage = unsafe extern "C" fn(FpdfTextPage);
type FnTextFindStart = unsafe extern "C" fn(FpdfTextPage, *const u16, c_ulong, c_int) -> FpdfSchHandle;
type FnTextFindNext = unsafe extern "C" fn(FpdfSchHandle) -> FpdfBool;
type FnTextGetSchResultIndex = unsafe extern "C" fn(FpdfSchHandle) -> c_int;
type FnTextGetSchCount = unsafe extern "C" fn(FpdfSchHandle) -> c_int;
type FnTextFindClose = unsafe extern "C" fn(FpdfSchHandle);
type FnTextCountRects = unsafe extern "C" fn(FpdfTextPage, c_int, c_int) -> c_int;
type FnTextGetRect = unsafe extern "C" fn(
    FpdfTextPage,
    c_int,
    *mut f64,
    *mut f64,
    *mut f64,
    *mut f64,
) -> FpdfBool;
type FnTextCountChars = unsafe extern "C" fn(FpdfTextPage) -> c_int;
type FnTextGetUnicode = unsafe extern "C" fn(FpdfTextPage, c_int) -> u32;
type FnTextGetCharIndexAtPos =
    unsafe extern "C" fn(FpdfTextPage, f64, f64, f64, f64) -> c_int;
type FnTextGetText = unsafe extern "C" fn(FpdfTextPage, c_int, c_int, *mut u16) -> c_int;

// Annotations & Save
type FnPageCreateAnnot = unsafe extern "C" fn(FpdfPage, c_int) -> FpdfAnnotation;
type FnPageGetAnnotCount = unsafe extern "C" fn(FpdfPage) -> c_int;
type FnPageGetAnnot = unsafe extern "C" fn(FpdfPage, c_int) -> FpdfAnnotation;
type FnPageCloseAnnot = unsafe extern "C" fn(FpdfAnnotation);
type FnPageRemoveAnnot = unsafe extern "C" fn(FpdfPage, c_int) -> FpdfBool;
type FnAnnotGetSubtype = unsafe extern "C" fn(FpdfAnnotation) -> c_int;
type FnAnnotSetColor = unsafe extern "C" fn(
    FpdfAnnotation,
    c_int,
    u32,
    u32,
    u32,
    u32,
) -> FpdfBool;
type FnAnnotGetColor = unsafe extern "C" fn(
    FpdfAnnotation,
    c_int,
    *mut u32,
    *mut u32,
    *mut u32,
    *mut u32,
) -> FpdfBool;
type FnAnnotAppendAttachmentPoints =
    unsafe extern "C" fn(FpdfAnnotation, *const FsQuadPointsF) -> FpdfBool;
type FnAnnotCountAttachmentPoints = unsafe extern "C" fn(FpdfAnnotation) -> usize;
type FnAnnotGetAttachmentPoints =
    unsafe extern "C" fn(FpdfAnnotation, usize, *mut FsQuadPointsF) -> FpdfBool;
type FnAnnotSetRect = unsafe extern "C" fn(FpdfAnnotation, *const FsRectF) -> FpdfBool;
type FnAnnotGetRect = unsafe extern "C" fn(FpdfAnnotation, *mut FsRectF) -> FpdfBool;
type FnAnnotSetStringValue =
    unsafe extern "C" fn(FpdfAnnotation, *const c_char, *const u16) -> FpdfBool;
type FnAnnotGetStringValue =
    unsafe extern "C" fn(FpdfAnnotation, *const c_char, *mut u16, c_ulong) -> c_ulong;
type FnAnnotSetFlags = unsafe extern "C" fn(FpdfAnnotation, c_int) -> FpdfBool;
type FnAnnotSetAp = unsafe extern "C" fn(FpdfAnnotation, c_int, *const u16) -> FpdfBool;
type FnAnnotGetObjectCount = unsafe extern "C" fn(FpdfAnnotation) -> c_int;
type FnAnnotGetObject = unsafe extern "C" fn(FpdfAnnotation, c_int) -> FpdfPageObject;
type FnPageObjGetFillColor = unsafe extern "C" fn(
    FpdfPageObject,
    *mut u32,
    *mut u32,
    *mut u32,
    *mut u32,
) -> FpdfBool;
type FnSaveAsCopy =
    unsafe extern "C" fn(FpdfDocument, *mut FpdfFileWrite, FpdfDword) -> FpdfBool;

pub struct PdfiumApi {
    _lib: Library,
    init_library_with_config: FnInitLibraryWithConfig,
    destroy_library: FnDestroyLibrary,
    load_mem_document64: FnLoadMemDocument64,
    load_custom_document: FnLoadCustomDocument,
    close_document: FnCloseDocument,
    get_page_count: FnGetPageCount,
    get_page_size_by_index_f: FnGetPageSizeByIndexF,
    load_page: FnLoadPage,
    close_page: FnClosePage,
    page_to_device: FnPageToDevice,
    device_to_page: FnDeviceToPage,
    bitmap_create_ex: FnBitmapCreateEx,
    bitmap_fill_rect: FnBitmapFillRect,
    bitmap_destroy: FnBitmapDestroy,
    render_page_bitmap: FnRenderPageBitmap,
    get_last_error: FnGetLastError,

    bookmark_get_first_child: FnBookmarkGetFirstChild,
    bookmark_get_next_sibling: FnBookmarkGetNextSibling,
    bookmark_get_title: FnBookmarkGetTitle,
    bookmark_get_dest: FnBookmarkGetDest,
    bookmark_get_action: FnBookmarkGetAction,
    action_get_dest: FnActionGetDest,
    action_get_type: Option<FnActionGetType>,
    action_get_uri_path: Option<FnActionGetUriPath>,
    link_get_link_at_point: Option<FnLinkGetLinkAtPoint>,
    link_get_dest: Option<FnLinkGetDest>,
    link_get_action: Option<FnLinkGetAction>,
    dest_get_dest_page_index: FnDestGetDestPageIndex,
    dest_get_location_in_page: FnDestGetLocationInPage,

    text_load_page: FnTextLoadPage,
    text_close_page: FnTextClosePage,
    text_find_start: FnTextFindStart,
    text_find_next: FnTextFindNext,
    text_get_sch_result_index: FnTextGetSchResultIndex,
    text_get_sch_count: FnTextGetSchCount,
    text_find_close: FnTextFindClose,
    text_count_rects: FnTextCountRects,
    text_get_rect: FnTextGetRect,
    text_count_chars: FnTextCountChars,
    text_get_unicode: FnTextGetUnicode,
    text_get_char_index_at_pos: FnTextGetCharIndexAtPos,
    text_get_text: FnTextGetText,

    page_create_annot: FnPageCreateAnnot,
    page_get_annot_count: FnPageGetAnnotCount,
    page_get_annot: FnPageGetAnnot,
    page_close_annot: FnPageCloseAnnot,
    page_remove_annot: FnPageRemoveAnnot,
    annot_get_subtype: FnAnnotGetSubtype,
    annot_set_color: FnAnnotSetColor,
    annot_get_color: FnAnnotGetColor,
    annot_append_attachment_points: FnAnnotAppendAttachmentPoints,
    annot_count_attachment_points: FnAnnotCountAttachmentPoints,
    annot_get_attachment_points: FnAnnotGetAttachmentPoints,
    annot_set_rect: FnAnnotSetRect,
    annot_get_rect: FnAnnotGetRect,
    annot_set_string_value: FnAnnotSetStringValue,
    annot_get_string_value: FnAnnotGetStringValue,
    annot_set_flags: FnAnnotSetFlags,
    annot_set_ap: FnAnnotSetAp,
    annot_get_object_count: FnAnnotGetObjectCount,
    annot_get_object: FnAnnotGetObject,
    page_obj_get_fill_color: FnPageObjGetFillColor,
    save_as_copy: FnSaveAsCopy,
}

impl PdfiumApi {
    pub fn load() -> Result<Self, String> {
        let dll_path = resolve_pdfium_dll()?;
        unsafe {
            let lib = Library::new(&dll_path)
                .map_err(|e| format!("Failed to load {}: {e}", dll_path.display()))?;

            macro_rules! load_sym {
                ($name:literal, $ty:ty) => {{
                    let sym: Symbol<'_, $ty> = lib
                        .get($name)
                        .map_err(|e| format!("Missing symbol {}: {e}", String::from_utf8_lossy($name)))?;
                    *sym
                }};
            }

            let api = Self {
                init_library_with_config: load_sym!(b"FPDF_InitLibraryWithConfig\0", FnInitLibraryWithConfig),
                destroy_library: load_sym!(b"FPDF_DestroyLibrary\0", FnDestroyLibrary),
                load_mem_document64: load_sym!(b"FPDF_LoadMemDocument64\0", FnLoadMemDocument64),
                load_custom_document: load_sym!(b"FPDF_LoadCustomDocument\0", FnLoadCustomDocument),
                close_document: load_sym!(b"FPDF_CloseDocument\0", FnCloseDocument),
                get_page_count: load_sym!(b"FPDF_GetPageCount\0", FnGetPageCount),
                get_page_size_by_index_f: load_sym!(b"FPDF_GetPageSizeByIndexF\0", FnGetPageSizeByIndexF),
                load_page: load_sym!(b"FPDF_LoadPage\0", FnLoadPage),
                close_page: load_sym!(b"FPDF_ClosePage\0", FnClosePage),
                page_to_device: load_sym!(b"FPDF_PageToDevice\0", FnPageToDevice),
                device_to_page: load_sym!(b"FPDF_DeviceToPage\0", FnDeviceToPage),
                bitmap_create_ex: load_sym!(b"FPDFBitmap_CreateEx\0", FnBitmapCreateEx),
                bitmap_fill_rect: load_sym!(b"FPDFBitmap_FillRect\0", FnBitmapFillRect),
                bitmap_destroy: load_sym!(b"FPDFBitmap_Destroy\0", FnBitmapDestroy),
                render_page_bitmap: load_sym!(b"FPDF_RenderPageBitmap\0", FnRenderPageBitmap),
                get_last_error: load_sym!(b"FPDF_GetLastError\0", FnGetLastError),

                bookmark_get_first_child: load_sym!(b"FPDFBookmark_GetFirstChild\0", FnBookmarkGetFirstChild),
                bookmark_get_next_sibling: load_sym!(b"FPDFBookmark_GetNextSibling\0", FnBookmarkGetNextSibling),
                bookmark_get_title: load_sym!(b"FPDFBookmark_GetTitle\0", FnBookmarkGetTitle),
                bookmark_get_dest: load_sym!(b"FPDFBookmark_GetDest\0", FnBookmarkGetDest),
                bookmark_get_action: load_sym!(b"FPDFBookmark_GetAction\0", FnBookmarkGetAction),
                action_get_dest: load_sym!(b"FPDFAction_GetDest\0", FnActionGetDest),
                action_get_type: lib
                    .get::<FnActionGetType>(b"FPDFAction_GetType\0")
                    .ok()
                    .map(|s| *s),
                action_get_uri_path: lib
                    .get::<FnActionGetUriPath>(b"FPDFAction_GetURIPath\0")
                    .ok()
                    .map(|s| *s),
                link_get_link_at_point: lib
                    .get::<FnLinkGetLinkAtPoint>(b"FPDFLink_GetLinkAtPoint\0")
                    .ok()
                    .map(|s| *s),
                link_get_dest: lib
                    .get::<FnLinkGetDest>(b"FPDFLink_GetDest\0")
                    .ok()
                    .map(|s| *s),
                link_get_action: lib
                    .get::<FnLinkGetAction>(b"FPDFLink_GetAction\0")
                    .ok()
                    .map(|s| *s),
                dest_get_dest_page_index: load_sym!(b"FPDFDest_GetDestPageIndex\0", FnDestGetDestPageIndex),
                dest_get_location_in_page: load_sym!(b"FPDFDest_GetLocationInPage\0", FnDestGetLocationInPage),

                text_load_page: load_sym!(b"FPDFText_LoadPage\0", FnTextLoadPage),
                text_close_page: load_sym!(b"FPDFText_ClosePage\0", FnTextClosePage),
                text_find_start: load_sym!(b"FPDFText_FindStart\0", FnTextFindStart),
                text_find_next: load_sym!(b"FPDFText_FindNext\0", FnTextFindNext),
                text_get_sch_result_index: load_sym!(b"FPDFText_GetSchResultIndex\0", FnTextGetSchResultIndex),
                text_get_sch_count: load_sym!(b"FPDFText_GetSchCount\0", FnTextGetSchCount),
                text_find_close: load_sym!(b"FPDFText_FindClose\0", FnTextFindClose),
                text_count_rects: load_sym!(b"FPDFText_CountRects\0", FnTextCountRects),
                text_get_rect: load_sym!(b"FPDFText_GetRect\0", FnTextGetRect),
                text_count_chars: load_sym!(b"FPDFText_CountChars\0", FnTextCountChars),
                text_get_unicode: load_sym!(b"FPDFText_GetUnicode\0", FnTextGetUnicode),
                text_get_char_index_at_pos: load_sym!(b"FPDFText_GetCharIndexAtPos\0", FnTextGetCharIndexAtPos),
                text_get_text: load_sym!(b"FPDFText_GetText\0", FnTextGetText),

                page_create_annot: load_sym!(b"FPDFPage_CreateAnnot\0", FnPageCreateAnnot),
                page_get_annot_count: load_sym!(b"FPDFPage_GetAnnotCount\0", FnPageGetAnnotCount),
                page_get_annot: load_sym!(b"FPDFPage_GetAnnot\0", FnPageGetAnnot),
                page_close_annot: load_sym!(b"FPDFPage_CloseAnnot\0", FnPageCloseAnnot),
                page_remove_annot: load_sym!(b"FPDFPage_RemoveAnnot\0", FnPageRemoveAnnot),
                annot_get_subtype: load_sym!(b"FPDFAnnot_GetSubtype\0", FnAnnotGetSubtype),
                annot_set_color: load_sym!(b"FPDFAnnot_SetColor\0", FnAnnotSetColor),
                annot_get_color: load_sym!(b"FPDFAnnot_GetColor\0", FnAnnotGetColor),
                annot_append_attachment_points: load_sym!(b"FPDFAnnot_AppendAttachmentPoints\0", FnAnnotAppendAttachmentPoints),
                annot_count_attachment_points: load_sym!(b"FPDFAnnot_CountAttachmentPoints\0", FnAnnotCountAttachmentPoints),
                annot_get_attachment_points: load_sym!(b"FPDFAnnot_GetAttachmentPoints\0", FnAnnotGetAttachmentPoints),
                annot_set_rect: load_sym!(b"FPDFAnnot_SetRect\0", FnAnnotSetRect),
                annot_get_rect: load_sym!(b"FPDFAnnot_GetRect\0", FnAnnotGetRect),
                annot_set_string_value: load_sym!(b"FPDFAnnot_SetStringValue\0", FnAnnotSetStringValue),
                annot_get_string_value: load_sym!(b"FPDFAnnot_GetStringValue\0", FnAnnotGetStringValue),
                annot_set_flags: load_sym!(b"FPDFAnnot_SetFlags\0", FnAnnotSetFlags),
                annot_set_ap: load_sym!(b"FPDFAnnot_SetAP\0", FnAnnotSetAp),
                annot_get_object_count: load_sym!(b"FPDFAnnot_GetObjectCount\0", FnAnnotGetObjectCount),
                annot_get_object: load_sym!(b"FPDFAnnot_GetObject\0", FnAnnotGetObject),
                page_obj_get_fill_color: load_sym!(b"FPDFPageObj_GetFillColor\0", FnPageObjGetFillColor),
                save_as_copy: load_sym!(b"FPDF_SaveAsCopy\0", FnSaveAsCopy),
                _lib: lib,
            };

            let cfg = FpdfLibraryConfig {
                version: 2,
                m_p_user_font_paths: std::ptr::null(),
                m_p_isolate: std::ptr::null_mut(),
                m_v8_embedder_slot: 0,
            };
            (api.init_library_with_config)(&cfg);
            Ok(api)
        }
    }

    pub fn open_file(&self, path: &Path) -> Result<PdfiumDocHandle, String> {
        let meta = std::fs::metadata(path)
            .map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
        let file_len = meta.len();
        if file_len == 0 {
            return Err("PDF file is empty".to_string());
        }

        // Fast path: load small PDFs into memory once; stream larger PDFs with a 64 KiB
        // buffered reader (threshold adapts to system RAM: 2 MiB on 4GB, 4 MiB on 8GB, 8 MiB on 16GB+).
        let in_mem_limit = MemoryProfile::detect().in_memory_threshold_bytes;
        if file_len <= in_mem_limit {
            let bytes = std::fs::read(path)
                .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
            let boxed = bytes.into_boxed_slice();
            let doc = unsafe {
                (self.load_mem_document64)(
                    boxed.as_ptr() as *const c_void,
                    boxed.len(),
                    std::ptr::null(),
                )
            };
            if doc.is_null() {
                let err = unsafe { (self.get_last_error)() };
                return Err(format!("PDFium failed to open PDF (code {err})"));
            }
            return Ok(PdfiumDocHandle {
                raw: doc,
                _backing: DocBacking::Memory(boxed),
            });
        }

        if file_len > u32::MAX as u64 {
            return Err("PDF file exceeds 4 GiB custom-reader limit".to_string());
        }
        let file = File::open(path)
            .map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
        let mut boxed_stream = Box::new(BufferedFileStream {
            file,
            file_len,
            buf: vec![0u8; STREAM_READ_BUF_BYTES],
            buf_start: 0,
            buf_len: 0,
        });
        let stream_ptr = (&mut *boxed_stream as *mut BufferedFileStream) as *mut c_void;
        let mut access = Box::new(FpdfFileAccess {
            m_file_len: file_len as c_ulong,
            m_get_block: Some(read_file_block),
            m_param: stream_ptr,
        });

        let doc = unsafe { (self.load_custom_document)(&mut *access, std::ptr::null()) };
        if doc.is_null() {
            let err = unsafe { (self.get_last_error)() };
            return Err(format!("PDFium failed to open PDF (code {err})"));
        }

        Ok(PdfiumDocHandle {
            raw: doc,
            _backing: DocBacking::Stream {
                _access: access,
                _stream: boxed_stream,
            },
        })
    }

    pub fn close_document(&self, doc: PdfiumDocHandle) {
        unsafe {
            (self.close_document)(doc.raw);
        }
        // `_backing` drops strictly AFTER FPDF_CloseDocument finishes.
    }

    pub fn page_count(&self, doc: &PdfiumDocHandle) -> usize {
        let count = unsafe { (self.get_page_count)(doc.raw) };
        count.max(0) as usize
    }

    pub fn page_size_pt(&self, doc: &PdfiumDocHandle, page_index: usize) -> (f32, f32) {
        let mut size = FsSizeF::default();
        let ok = unsafe {
            (self.get_page_size_by_index_f)(doc.raw, page_index as c_int, &mut size)
        };
        if ok != 0 && size.width > 1.0 && size.height > 1.0 {
            (size.width, size.height)
        } else {
            (595.28, 841.89)
        }
    }

    pub fn load_page(&self, doc: &PdfiumDocHandle, page_index: usize) -> Option<FpdfPage> {
        let p = unsafe { (self.load_page)(doc.raw, page_index as c_int) };
        if p.is_null() {
            None
        } else {
            Some(p)
        }
    }

    pub fn close_page(&self, page: FpdfPage) {
        unsafe {
            (self.close_page)(page);
        }
    }

    pub fn load_text_page(&self, page: FpdfPage) -> Option<FpdfTextPage> {
        let tp = unsafe { (self.text_load_page)(page) };
        if tp.is_null() {
            None
        } else {
            Some(tp)
        }
    }

    pub fn close_text_page(&self, text_page: FpdfTextPage) {
        unsafe {
            (self.text_close_page)(text_page);
        }
    }

    /// Converts normalized `[0..1]` top-left page coordinates into rotation-aware PDF user points.
    pub fn norm_to_page_pt(&self, page: FpdfPage, nx: f32, ny: f32) -> Option<(f64, f64)> {
        const NORM_SCALE: c_int = 10_000;
        let dx = (nx.clamp(0.0, 1.0) * NORM_SCALE as f32).round() as c_int;
        let dy = (ny.clamp(0.0, 1.0) * NORM_SCALE as f32).round() as c_int;
        let (mut px, mut py) = (0.0, 0.0);
        let ok = unsafe {
            (self.device_to_page)(
                page, 0, 0, NORM_SCALE, NORM_SCALE, 0, dx, dy, &mut px, &mut py,
            )
        };
        if ok != 0 {
            Some((px, py))
        } else {
            None
        }
    }

    /// Converts a PDF user-space rectangle `(left, top, right, bottom)` into normalized `[0..1]`
    /// top-left display coordinates (rotation- and cropbox-aware).
    pub fn pdf_rect_to_norm(
        &self,
        page: FpdfPage,
        left: f64,
        top: f64,
        right: f64,
        bottom: f64,
    ) -> Option<NormRect> {
        const NORM_SCALE: c_int = 10_000;
        let (mut x0, mut y0, mut x1, mut y1) = (0, 0, 0, 0);
        let (ok0, ok1) = unsafe {
            (
                (self.page_to_device)(
                    page, 0, 0, NORM_SCALE, NORM_SCALE, 0, left, top, &mut x0, &mut y0,
                ),
                (self.page_to_device)(
                    page, 0, 0, NORM_SCALE, NORM_SCALE, 0, right, bottom, &mut x1, &mut y1,
                ),
            )
        };
        if ok0 == 0 || ok1 == 0 {
            return None;
        }
        let nl = (x0.min(x1) as f32 / NORM_SCALE as f32).clamp(0.0, 1.0);
        let nr = (x0.max(x1) as f32 / NORM_SCALE as f32).clamp(0.0, 1.0);
        let nt = (y0.min(y1) as f32 / NORM_SCALE as f32).clamp(0.0, 1.0);
        let nb = (y0.max(y1) as f32 / NORM_SCALE as f32).clamp(0.0, 1.0);
        if nr > nl && nb > nt {
            Some(NormRect {
                left: nl,
                top: nt,
                right: nr,
                bottom: nb,
            })
        } else {
            None
        }
    }

    fn find_char_index_near(
        &self,
        text_page: FpdfTextPage,
        px: f64,
        py: f64,
        allow_wide: bool,
    ) -> Option<c_int> {
        let tolerances: &[(f64, f64)] = if allow_wide {
            &[(8.0, 8.0), (18.0, 14.0), (36.0, 22.0), (72.0, 32.0)]
        } else {
            &[(8.0, 8.0), (16.0, 12.0)]
        };
        for &(tx, ty) in tolerances {
            let idx = unsafe { (self.text_get_char_index_at_pos)(text_page, px, py, tx, ty) };
            if idx >= 0 {
                return Some(idx);
            }
        }
        None
    }

    /// On-demand PDF link resolution at normalized top-left page coordinates `(norm_x, norm_y)`.
    /// Zero background RAM cost (never pre-scans links across all pages).
    pub fn link_at_norm_point(
        &self,
        doc: &PdfiumDocHandle,
        page: FpdfPage,
        page_sizes_pt: &[(f32, f32)],
        norm_x: f32,
        norm_y: f32,
    ) -> Option<PdfLinkTarget> {
        let get_link = self.link_get_link_at_point?;
        let (mut pdf_x, mut pdf_y) = (0.0f64, 0.0f64);
        let ok = unsafe {
            (self.device_to_page)(
                page,
                0,
                0,
                10000,
                10000,
                0,
                (norm_x.clamp(0.0, 1.0) * 10000.0).round() as c_int,
                (norm_y.clamp(0.0, 1.0) * 10000.0).round() as c_int,
                &mut pdf_x,
                &mut pdf_y,
            )
        };
        if ok == 0 {
            return None;
        }
        let link = unsafe { get_link(page, pdf_x, pdf_y) };
        if link.is_null() {
            return None;
        }

        // 1. Direct destination
        let mut dest = if let Some(f) = self.link_get_dest {
            unsafe { f(doc.raw, link) }
        } else {
            std::ptr::null_mut()
        };

        // 2. Action (GOTO or URI)
        if dest.is_null() {
            if let Some(get_act) = self.link_get_action {
                let act = unsafe { get_act(link) };
                if !act.is_null() {
                    let act_type = self
                        .action_get_type
                        .map(|f| unsafe { f(act) })
                        .unwrap_or(0);
                    // PDFACTION_URI = 3
                    if act_type == 3 {
                        if let Some(get_uri) = self.action_get_uri_path {
                            let len = unsafe {
                                get_uri(doc.raw, act, std::ptr::null_mut(), 0)
                            };
                            if len > 1 && len <= 4096 {
                                let mut buf = vec![0u8; len as usize];
                                let written = unsafe {
                                    get_uri(doc.raw, act, buf.as_mut_ptr() as *mut c_void, len)
                                };
                                if written > 0 {
                                    let end = buf
                                        .iter()
                                        .position(|&b| b == 0)
                                        .unwrap_or(buf.len());
                                    if let Ok(s) = std::str::from_utf8(&buf[..end]) {
                                        let trimmed = s.trim();
                                        if !trimmed.is_empty() {
                                            return Some(PdfLinkTarget::Uri(trimmed.to_string()));
                                        }
                                    }
                                }
                            }
                        }
                        return None;
                    }
                    // PDFACTION_GOTO = 1
                    dest = unsafe { (self.action_get_dest)(doc.raw, act) };
                }
            }
        }

        if dest.is_null() {
            return None;
        }
        let p_idx = unsafe { (self.dest_get_dest_page_index)(doc.raw, dest) };
        if p_idx < 0 || (p_idx as usize) >= page_sizes_pt.len() {
            return None;
        }
        let page_index = p_idx as usize;
        let (mut has_x, mut has_y, mut has_z) = (0, 0, 0);
        let (mut dx, mut dy, mut dz) = (0.0f32, 0.0f32, 0.0f32);
        let y_frac = if unsafe {
            (self.dest_get_location_in_page)(
                dest,
                &mut has_x,
                &mut has_y,
                &mut has_z,
                &mut dx,
                &mut dy,
                &mut dz,
            )
        } != 0
            && has_y != 0
        {
            let h = page_sizes_pt[page_index].1.max(1.0);
            Some((1.0 - dy / h).clamp(0.0, 1.0))
        } else {
            None
        };
        Some(PdfLinkTarget::Page { page_index, y_frac })
    }

    fn build_selection_info(
        &self,
        page: FpdfPage,
        text_page: FpdfTextPage,
        page_index: usize,
        start_idx: c_int,
        end_idx: c_int,
    ) -> Option<TextSelectionInfo> {
        let total = unsafe { (self.text_count_chars)(text_page) };
        if total <= 0 {
            return None;
        }
        let s = start_idx.min(end_idx).clamp(0, total - 1);
        let e = start_idx.max(end_idx).clamp(0, total - 1);
        let count = e - s + 1;
        if count <= 0 {
            return None;
        }

        let rect_count = unsafe { (self.text_count_rects)(text_page, s, count) };
        if rect_count <= 0 {
            return None;
        }

        let mut raw_segments: Vec<(NormRect, [f32; 4])> = Vec::with_capacity(rect_count as usize);

        for r in 0..rect_count {
            let (mut l, mut t, mut ri, mut b) = (0.0, 0.0, 0.0, 0.0);
            if unsafe { (self.text_get_rect)(text_page, r, &mut l, &mut t, &mut ri, &mut b) } != 0 {
                if let Some(nr) = self.pdf_rect_to_norm(page, l, t, ri, b) {
                    let xl = l.min(ri) as f32;
                    let xr = l.max(ri) as f32;
                    let yb = b.min(t) as f32;
                    let yt = b.max(t) as f32;
                    raw_segments.push((nr, [xl, yt, xr, yb]));
                }
            }
        }
        if raw_segments.is_empty() {
            return None;
        }

        let merged = merge_line_segments(raw_segments);
        let mut rects = Vec::with_capacity(merged.len());
        let mut quad_points_pdf = Vec::with_capacity(merged.len());
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for (nr, [xl, yt, xr, yb]) in merged {
            rects.push(nr);
            min_x = min_x.min(xl);
            max_x = max_x.max(xr);
            min_y = min_y.min(yb);
            max_y = max_y.max(yt);
            // PDFium / Acrobat standard QuadPoints order: TL, TR, BL, BR
            quad_points_pdf.push([xl, yt, xr, yt, xl, yb, xr, yb]);
        }
        if rects.is_empty() || !min_x.is_finite() {
            return None;
        }

        let mut buf = vec![0u16; (count as usize) + 4];
        let written = unsafe { (self.text_get_text)(text_page, s, count, buf.as_mut_ptr()) };
        let text = if written > 1 {
            let used = ((written - 1) as usize).min(buf.len());
            let slice = &buf[..used];
            let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
            String::from_utf16_lossy(trimmed)
        } else {
            String::new()
        };

        Some(TextSelectionInfo {
            page_index,
            rects,
            quad_points_pdf,
            bounds_pdf: [min_x, max_y, max_x, min_y],
            text,
        })
    }

    /// Selects a character range between two normalized page coordinates.
    pub fn select_text_range(
        &self,
        page: FpdfPage,
        text_page: FpdfTextPage,
        page_index: usize,
        start_norm: (f32, f32),
        end_norm: (f32, f32),
    ) -> Option<TextSelectionInfo> {
        let (sx, sy) = self.norm_to_page_pt(page, start_norm.0, start_norm.1)?;
        let (ex, ey) = self.norm_to_page_pt(page, end_norm.0, end_norm.1)?;
        let i0 = self.find_char_index_near(text_page, sx, sy, true)?;
        let i1 = self.find_char_index_near(text_page, ex, ey, true)?;
        self.build_selection_info(page, text_page, page_index, i0, i1)
    }

    /// Double-click word selection (Unicode-aware, supports Vietnamese diacritics).
    pub fn select_word_at(
        &self,
        page: FpdfPage,
        text_page: FpdfTextPage,
        page_index: usize,
        norm: (f32, f32),
    ) -> Option<TextSelectionInfo> {
        let (px, py) = self.norm_to_page_pt(page, norm.0, norm.1)?;
        let idx = self.find_char_index_near(text_page, px, py, false)?;
        let total = unsafe { (self.text_count_chars)(text_page) };
        if total <= 0 {
            return None;
        }
        let is_word = |k: c_int| -> bool {
            if k < 0 || k >= total {
                return false;
            }
            let cp = unsafe { (self.text_get_unicode)(text_page, k) };
            char::from_u32(cp).is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
        };

        let mut start = idx;
        let mut end = idx;
        if is_word(idx) {
            while start > 0 && is_word(start - 1) {
                start -= 1;
            }
            while end + 1 < total && is_word(end + 1) {
                end += 1;
            }
        }
        self.build_selection_info(page, text_page, page_index, start, end)
    }

    fn read_annot_string(&self, annot: FpdfAnnotation, key: &[u8]) -> String {
        unsafe {
            let bytes = (self.annot_get_string_value)(
                annot,
                key.as_ptr() as *const c_char,
                std::ptr::null_mut(),
                0,
            ) as usize;
            if bytes <= 2 {
                return String::new();
            }
            let mut buf = vec![0u16; bytes / 2 + 1];
            let written = (self.annot_get_string_value)(
                annot,
                key.as_ptr() as *const c_char,
                buf.as_mut_ptr(),
                (buf.len() * 2) as c_ulong,
            ) as usize;
            let units = (written / 2).min(buf.len());
            let slice = &buf[..units];
            let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
            String::from_utf16_lossy(trimmed)
        }
    }

    fn read_annot_color(&self, annot: FpdfAnnotation, subtype: AnnotSubtype) -> (u32, u8) {
        let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
        let ok = unsafe {
            (self.annot_get_color)(
                annot,
                FPDFANNOT_COLORTYPE_COLOR,
                &mut r,
                &mut g,
                &mut b,
                &mut a,
            )
        };
        if ok != 0 {
            let rgb = ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF);
            return (rgb, (a & 0xFF) as u8);
        }
        // Fallback for annotations whose color lives inside an embedded /AP stream
        let obj_count = unsafe { (self.annot_get_object_count)(annot) };
        for i in 0..obj_count {
            let obj = unsafe { (self.annot_get_object)(annot, i) };
            if !obj.is_null() {
                let ok_obj =
                    unsafe { (self.page_obj_get_fill_color)(obj, &mut r, &mut g, &mut b, &mut a) };
                if ok_obj != 0 {
                    let rgb = ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF);
                    return (rgb, (a & 0xFF) as u8);
                }
            }
        }
        match subtype {
            AnnotSubtype::Highlight => (0xFDE047, 150),
            AnnotSubtype::StickyNote => (0xFDE047, 255),
        }
    }

    /// Reads all interactive Highlight and Sticky Note annotations on a loaded page.
    pub fn extract_page_annotations(
        &self,
        page: FpdfPage,
        page_index: usize,
    ) -> Vec<PdfAnnotation> {
        let count = unsafe { (self.page_get_annot_count)(page) };
        if count <= 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for idx in 0..count {
            let annot = unsafe { (self.page_get_annot)(page, idx) };
            if annot.is_null() {
                continue;
            }
            let raw_subtype = unsafe { (self.annot_get_subtype)(annot) };
            let subtype = match raw_subtype {
                FPDF_ANNOT_HIGHLIGHT => AnnotSubtype::Highlight,
                FPDF_ANNOT_TEXT => AnnotSubtype::StickyNote,
                _ => {
                    unsafe { (self.page_close_annot)(annot) };
                    continue;
                }
            };

            let (color_rgb, alpha) = self.read_annot_color(annot, subtype);
            let contents = self.read_annot_string(annot, b"Contents\0");
            let author = self.read_annot_string(annot, b"T\0");

            let mut rects = Vec::new();
            if subtype == AnnotSubtype::Highlight {
                let qcount = unsafe { (self.annot_count_attachment_points)(annot) };
                for qi in 0..qcount {
                    let mut qp = FsQuadPointsF::default();
                    if unsafe { (self.annot_get_attachment_points)(annot, qi, &mut qp) } != 0 {
                        let xl = qp.x1.min(qp.x2).min(qp.x3).min(qp.x4) as f64;
                        let xr = qp.x1.max(qp.x2).max(qp.x3).max(qp.x4) as f64;
                        let yb = qp.y1.min(qp.y2).min(qp.y3).min(qp.y4) as f64;
                        let yt = qp.y1.max(qp.y2).max(qp.y3).max(qp.y4) as f64;
                        if let Some(nr) = self.pdf_rect_to_norm(page, xl, yt, xr, yb) {
                            rects.push(nr);
                        }
                    }
                }
            }

            let mut pdf_rect = FsRectF::default();
            let rect_norm = if unsafe { (self.annot_get_rect)(annot, &mut pdf_rect) } != 0 {
                self.pdf_rect_to_norm(
                    page,
                    pdf_rect.left as f64,
                    pdf_rect.top as f64,
                    pdf_rect.right as f64,
                    pdf_rect.bottom as f64,
                )
            } else {
                None
            };

            if rects.is_empty() {
                if let Some(rn) = rect_norm {
                    rects.push(rn);
                }
            }

            let bounds = if let Some(first) = rects.first().copied() {
                rects.iter().skip(1).fold(first, |acc, r| NormRect {
                    left: acc.left.min(r.left),
                    top: acc.top.min(r.top),
                    right: acc.right.max(r.right),
                    bottom: acc.bottom.max(r.bottom),
                })
            } else if let Some(rn) = rect_norm {
                rn
            } else {
                NormRect {
                    left: 0.05,
                    top: 0.05,
                    right: 0.08,
                    bottom: 0.08,
                }
            };

            unsafe { (self.page_close_annot)(annot) };

            out.push(PdfAnnotation {
                page_index,
                annot_index: idx as usize,
                subtype,
                color_rgb,
                alpha,
                rects,
                bounds,
                contents,
                author,
            });
        }
        out
    }

    /// Creates an ISO 32000-1 `FPDF_ANNOT_HIGHLIGHT` annotation with `QuadPoints`, RGBA color,
    /// and optional note contents. Returns its new annotation index on `page`.
    pub fn create_highlight_annot(
        &self,
        page: FpdfPage,
        quads_pdf: &[[f32; 8]],
        bounds_pdf: [f32; 4],
        color_rgb: u32,
        contents: &str,
    ) -> Result<usize, String> {
        if quads_pdf.is_empty() {
            return Err("No quad points for highlight".to_string());
        }
        unsafe {
            let annot = (self.page_create_annot)(page, FPDF_ANNOT_HIGHLIGHT);
            if annot.is_null() {
                return Err("FPDFPage_CreateAnnot(HIGHLIGHT) failed".to_string());
            }
            let _ = (self.annot_set_flags)(annot, FPDF_ANNOT_FLAG_PRINT);
            let rect = FsRectF {
                left: bounds_pdf[0],
                top: bounds_pdf[1],
                right: bounds_pdf[2],
                bottom: bounds_pdf[3],
            };
            let _ = (self.annot_set_rect)(annot, &rect);
            for q in quads_pdf {
                let qp = FsQuadPointsF {
                    x1: q[0],
                    y1: q[1],
                    x2: q[2],
                    y2: q[3],
                    x3: q[4],
                    y3: q[5],
                    x4: q[6],
                    y4: q[7],
                };
                let _ = (self.annot_append_attachment_points)(annot, &qp);
            }
            let r = (color_rgb >> 16) & 0xFF;
            let g = (color_rgb >> 8) & 0xFF;
            let b = color_rgb & 0xFF;
            let _ = (self.annot_set_color)(annot, FPDFANNOT_COLORTYPE_COLOR, r, g, b, 155);

            let author_u16: Vec<u16> = "AtomPDF".encode_utf16().chain(std::iter::once(0)).collect();
            let _ = (self.annot_set_string_value)(
                annot,
                b"T\0".as_ptr() as *const c_char,
                author_u16.as_ptr(),
            );
            if !contents.is_empty() {
                let c_u16: Vec<u16> = contents.encode_utf16().chain(std::iter::once(0)).collect();
                let _ = (self.annot_set_string_value)(
                    annot,
                    b"Contents\0".as_ptr() as *const c_char,
                    c_u16.as_ptr(),
                );
            }
            (self.page_close_annot)(annot);
            let new_idx = ((self.page_get_annot_count)(page) - 1).max(0) as usize;
            Ok(new_idx)
        }
    }

    /// Creates an ISO 32000-1 `FPDF_ANNOT_TEXT` (Sticky Note) pinned at normalized `(nx, ny)`.
    pub fn create_sticky_note_annot(
        &self,
        page: FpdfPage,
        page_size_pt: (f32, f32),
        norm: (f32, f32),
        color_rgb: u32,
        contents: &str,
    ) -> Result<usize, String> {
        let (px, py) = self
            .norm_to_page_pt(page, norm.0, norm.1)
            .ok_or_else(|| "DeviceToPage failed for sticky note".to_string())?;
        let half = 9.0f32;
        let max_w = page_size_pt.0.max(24.0);
        let max_h = page_size_pt.1.max(24.0);
        let cx = (px as f32).clamp(half, (max_w - half).max(half));
        let cy = (py as f32).clamp(half, (max_h - half).max(half));
        let rect = FsRectF {
            left: cx - half,
            top: cy + half,
            right: cx + half,
            bottom: cy - half,
        };

        unsafe {
            let annot = (self.page_create_annot)(page, FPDF_ANNOT_TEXT);
            if annot.is_null() {
                return Err("FPDFPage_CreateAnnot(TEXT) failed".to_string());
            }
            let _ = (self.annot_set_flags)(annot, FPDF_ANNOT_FLAG_PRINT);
            let _ = (self.annot_set_rect)(annot, &rect);
            let r = (color_rgb >> 16) & 0xFF;
            let g = (color_rgb >> 8) & 0xFF;
            let b = color_rgb & 0xFF;
            let _ = (self.annot_set_color)(annot, FPDFANNOT_COLORTYPE_COLOR, r, g, b, 255);
            self.apply_sticky_note_ap(annot, rect, r, g, b);

            let name_u16: Vec<u16> = "Comment".encode_utf16().chain(std::iter::once(0)).collect();
            let _ = (self.annot_set_string_value)(
                annot,
                b"Name\0".as_ptr() as *const c_char,
                name_u16.as_ptr(),
            );
            let author_u16: Vec<u16> = "AtomPDF".encode_utf16().chain(std::iter::once(0)).collect();
            let _ = (self.annot_set_string_value)(
                annot,
                b"T\0".as_ptr() as *const c_char,
                author_u16.as_ptr(),
            );
            let c_u16: Vec<u16> = contents.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = (self.annot_set_string_value)(
                annot,
                b"Contents\0".as_ptr() as *const c_char,
                c_u16.as_ptr(),
            );
            (self.page_close_annot)(annot);
            let new_idx = ((self.page_get_annot_count)(page) - 1).max(0) as usize;
            Ok(new_idx)
        }
    }

    /// Updates color and/or contents on an existing annotation (clearing AP first if recoloring).
    pub fn update_annot(
        &self,
        page: FpdfPage,
        annot_index: usize,
        color_rgb: Option<u32>,
        contents: Option<&str>,
    ) -> Result<(), String> {
        unsafe {
            let annot = (self.page_get_annot)(page, annot_index as c_int);
            if annot.is_null() {
                return Err("Annotation not found".to_string());
            }
            if let Some(rgb) = color_rgb {
                let raw_sub = (self.annot_get_subtype)(annot);
                let alpha = if raw_sub == FPDF_ANNOT_HIGHLIGHT { 155 } else { 255 };
                // Clear existing appearance stream so FPDFAnnot_SetColor always takes effect
                let _ = (self.annot_set_ap)(annot, 0, std::ptr::null());
                let r = (rgb >> 16) & 0xFF;
                let g = (rgb >> 8) & 0xFF;
                let b = rgb & 0xFF;
                let _ = (self.annot_set_color)(annot, FPDFANNOT_COLORTYPE_COLOR, r, g, b, alpha);
                if raw_sub == FPDF_ANNOT_TEXT {
                    let mut rect = FsRectF::default();
                    if (self.annot_get_rect)(annot, &mut rect) != 0 {
                        self.apply_sticky_note_ap(annot, rect, r, g, b);
                    }
                }
            }
            if let Some(text) = contents {
                let u16s: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                let _ = (self.annot_set_string_value)(
                    annot,
                    b"Contents\0".as_ptr() as *const c_char,
                    u16s.as_ptr(),
                );
            }
            (self.page_close_annot)(annot);
            Ok(())
        }
    }

    /// Removes the annotation at `annot_index` from `page`.
    pub fn remove_annot(&self, page: FpdfPage, annot_index: usize) -> Result<(), String> {
        let ok = unsafe { (self.page_remove_annot)(page, annot_index as c_int) };
        if ok != 0 {
            Ok(())
        } else {
            Err("FPDFPage_RemoveAnnot failed".to_string())
        }
    }

    unsafe fn apply_sticky_note_ap(
        &self,
        annot: FpdfAnnotation,
        rect: FsRectF,
        r: u32,
        g: u32,
        b: u32,
    ) {
        let w = (rect.right - rect.left).abs().max(1.0);
        let h = (rect.top - rect.bottom).abs().max(1.0);
        let ap = format!(
            "{:.5} {:.5} {:.5} rg {:.2} {:.2} {:.2} {:.2} re f",
            r as f32 / 255.0,
            g as f32 / 255.0,
            b as f32 / 255.0,
            rect.left.min(rect.right),
            rect.bottom.min(rect.top),
            w,
            h
        );
        let ap_u16: Vec<u16> = ap.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = (self.annot_set_ap)(annot, 0, ap_u16.as_ptr());
    }

    /// Writes a full copy of `doc` to `tmp_path`, flushes & fsyncs, and validates `%PDF-` header.
    pub fn save_document_to_file(
        &self,
        doc: &PdfiumDocHandle,
        tmp_path: &Path,
    ) -> Result<u64, String> {
        let file = File::create(tmp_path)
            .map_err(|e| format!("Cannot create temp file {}: {e}", tmp_path.display()))?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        let mut custom = CustomFileWrite {
            base: FpdfFileWrite {
                version: 1,
                write_block: Some(write_file_block),
            },
            writer: &mut writer as *mut BufWriter<File>,
            error: None,
        };

        let ok = unsafe { (self.save_as_copy)(doc.raw, &mut custom.base, 0) };
        if let Some(err) = custom.error {
            let _ = std::fs::remove_file(tmp_path);
            return Err(format!("Write error while saving PDF: {err}"));
        }
        if ok == 0 {
            let _ = std::fs::remove_file(tmp_path);
            return Err("FPDF_SaveAsCopy returned false".to_string());
        }

        writer
            .flush()
            .map_err(|e| format!("Failed flushing temp PDF: {e}"))?;
        let inner = writer
            .into_inner()
            .map_err(|e| format!("Failed finalizing temp PDF: {e}"))?;
        inner
            .sync_all()
            .map_err(|e| format!("Failed syncing temp PDF to disk: {e}"))?;
        let len = inner
            .metadata()
            .map(|m| m.len())
            .unwrap_or(0);
        drop(inner);

        if len < 64 {
            let _ = std::fs::remove_file(tmp_path);
            return Err("Saved PDF temp file is unexpectedly tiny".to_string());
        }
        let mut header = [0u8; 5];
        if let Ok(mut check) = File::open(tmp_path) {
            use std::io::Read;
            if check.read_exact(&mut header).is_err() || &header != b"%PDF-" {
                let _ = std::fs::remove_file(tmp_path);
                return Err("Saved PDF failed %PDF- header validation".to_string());
            }
        }
        Ok(len)
    }

    /// Extracts the flattened document outline (bookmarks) safely with cycle protection.
    pub fn extract_outline(&self, doc: &PdfiumDocHandle, page_sizes_pt: &[(f32, f32)]) -> Vec<OutlineItem> {
        let mut out = Vec::new();
        let mut visited = HashSet::<usize>::new();
        unsafe {
            let first = (self.bookmark_get_first_child)(doc.raw, std::ptr::null_mut());
            self.walk_bookmarks(doc, first, 0, page_sizes_pt, &mut visited, &mut out);
        }
        out
    }

    unsafe fn walk_bookmarks(
        &self,
        doc: &PdfiumDocHandle,
        mut cur: FpdfBookmark,
        depth: u8,
        page_sizes_pt: &[(f32, f32)],
        visited: &mut HashSet<usize>,
        out: &mut Vec<OutlineItem>,
    ) {
        if depth > 12 {
            return;
        }
        while !cur.is_null() && out.len() < 2000 {
            if !visited.insert(cur as usize) {
                break;
            }
            let title_bytes = (self.bookmark_get_title)(cur, std::ptr::null_mut(), 0) as usize;
            let title = if title_bytes >= 2 {
                let mut u16buf = vec![0u16; title_bytes / 2 + 1];
                let written = (self.bookmark_get_title)(
                    cur,
                    u16buf.as_mut_ptr() as *mut c_void,
                    (u16buf.len() * 2) as c_ulong,
                ) as usize;
                let units = (written / 2).min(u16buf.len());
                let slice = &u16buf[..units];
                let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
                String::from_utf16_lossy(trimmed).trim().to_string()
            } else {
                String::new()
            };

            let mut dest = (self.bookmark_get_dest)(doc.raw, cur);
            if dest.is_null() {
                let action = (self.bookmark_get_action)(cur);
                if !action.is_null() {
                    dest = (self.action_get_dest)(doc.raw, action);
                }
            }

            if !dest.is_null() {
                let p_idx = (self.dest_get_dest_page_index)(doc.raw, dest);
                if p_idx >= 0 && (p_idx as usize) < page_sizes_pt.len() {
                    let pi = p_idx as usize;
                    let mut has_x = 0;
                    let mut has_y = 0;
                    let mut has_z = 0;
                    let mut dx = 0.0f32;
                    let mut dy = 0.0f32;
                    let mut dz = 0.0f32;
                    let y_frac = if (self.dest_get_location_in_page)(
                        dest,
                        &mut has_x,
                        &mut has_y,
                        &mut has_z,
                        &mut dx,
                        &mut dy,
                        &mut dz,
                    ) != 0
                        && has_y != 0
                    {
                        let ph = page_sizes_pt[pi].1.max(1.0);
                        Some(((ph - dy) / ph).clamp(0.0, 1.0))
                    } else {
                        None
                    };

                    if !title.is_empty() {
                        out.push(OutlineItem {
                            title,
                            depth,
                            page_index: pi,
                            y_frac,
                        });
                    }
                }
            }

            let child = (self.bookmark_get_first_child)(doc.raw, cur);
            if !child.is_null() {
                self.walk_bookmarks(doc, child, depth + 1, page_sizes_pt, visited, out);
            }
            cur = (self.bookmark_get_next_sibling)(doc.raw, cur);
        }
    }

    /// Searches a single loaded page for `query_utf16` (null-terminated) and returns
    /// rotation-aware normalized `[0..1]` highlight rects per match.
    pub fn search_page_matches(
        &self,
        page: FpdfPage,
        page_index: usize,
        query_utf16: &[u16],
    ) -> Vec<SearchMatch> {
        let mut results = Vec::new();
        unsafe {
            let text_page = (self.text_load_page)(page);
            if text_page.is_null() {
                return results;
            }
            let sch = (self.text_find_start)(text_page, query_utf16.as_ptr(), 0, 0);
            if !sch.is_null() {
                const NORM_SCALE: c_int = 10_000;
                while (self.text_find_next)(sch) != 0 && results.len() < 400 {
                    let start = (self.text_get_sch_result_index)(sch);
                    let count = (self.text_get_sch_count)(sch);
                    if start < 0 || count <= 0 {
                        continue;
                    }
                    let rect_count = (self.text_count_rects)(text_page, start, count);
                    if rect_count <= 0 {
                        continue;
                    }
                    let mut rects = Vec::with_capacity(rect_count as usize);
                    for r in 0..rect_count {
                        let (mut l, mut t, mut ri, mut b) = (0.0, 0.0, 0.0, 0.0);
                        if (self.text_get_rect)(text_page, r, &mut l, &mut t, &mut ri, &mut b) != 0 {
                            let (mut x0, mut y0, mut x1, mut y1) = (0, 0, 0, 0);
                            let ok0 = (self.page_to_device)(
                                page, 0, 0, NORM_SCALE, NORM_SCALE, 0, l, t, &mut x0, &mut y0,
                            );
                            let ok1 = (self.page_to_device)(
                                page, 0, 0, NORM_SCALE, NORM_SCALE, 0, ri, b, &mut x1, &mut y1,
                            );
                            if ok0 != 0 && ok1 != 0 {
                                let nl = (x0.min(x1) as f32 / NORM_SCALE as f32).clamp(0.0, 1.0);
                                let nr = (x0.max(x1) as f32 / NORM_SCALE as f32).clamp(0.0, 1.0);
                                let nt = (y0.min(y1) as f32 / NORM_SCALE as f32).clamp(0.0, 1.0);
                                let nb = (y0.max(y1) as f32 / NORM_SCALE as f32).clamp(0.0, 1.0);
                                if nr > nl && nb > nt {
                                    rects.push(NormRect {
                                        left: nl,
                                        top: nt,
                                        right: nr,
                                        bottom: nb,
                                    });
                                }
                            }
                        }
                    }
                    if let Some(first) = rects.first() {
                        let y_frac = (first.top + first.bottom) * 0.5;
                        results.push(SearchMatch {
                            page_index,
                            rects,
                            y_frac,
                        });
                    }
                }
                (self.text_find_close)(sch);
            }
            (self.text_close_page)(text_page);
        }
        results
    }

    /// Renders a full page or clipped tile directly into an opaque BGRA8888 buffer.
    /// Zero post-render CPU alpha pass needed (Direct2D consumes it with `D2D1_ALPHA_MODE_IGNORE`).
    pub fn render_tile_bgra(
        &self,
        page: FpdfPage,
        full_page_w: i32,
        full_page_h: i32,
        tile_origin_x: i32,
        tile_origin_y: i32,
        tile_w: i32,
        tile_h: i32,
        bg_argb: u32,
    ) -> Result<Vec<u8>, String> {
        if tile_w <= 0 || tile_h <= 0 || full_page_w <= 0 || full_page_h <= 0 {
            return Err("Invalid tile render dimensions".to_string());
        }
        let stride = tile_w * 4;
        let byte_len = (stride as usize) * (tile_h as usize);
        let mut pixels = vec![0xFFu8; byte_len];

        unsafe {
            let bmp = (self.bitmap_create_ex)(
                tile_w,
                tile_h,
                FPDF_BITMAP_BGRA,
                pixels.as_mut_ptr() as *mut c_void,
                stride,
            );
            if bmp.is_null() {
                return Err("FPDFBitmap_CreateEx returned null".to_string());
            }

            if bg_argb != 0xFFFFFFFF {
                (self.bitmap_fill_rect)(bmp, 0, 0, tile_w, tile_h, bg_argb as FpdfDword);
            }
            (self.render_page_bitmap)(
                bmp,
                page,
                -tile_origin_x,
                -tile_origin_y,
                full_page_w,
                full_page_h,
                0,
                FPDF_ANNOT | FPDF_LCD_TEXT,
            );
            (self.bitmap_destroy)(bmp);
        }

        Ok(pixels)
    }

    /// Renders a full page into an opaque BGRA8888 buffer using `FPDF_PRINTING` (no LCD subpixel fringes).
    pub fn render_page_bgra_for_print(
        &self,
        page: FpdfPage,
        width: i32,
        height: i32,
    ) -> Result<Vec<u8>, String> {
        if width <= 0 || height <= 0 {
            return Err("Invalid print page dimensions".to_string());
        }
        let stride = width * 4;
        let byte_len = (stride as usize) * (height as usize);
        let mut pixels = vec![0xFFu8; byte_len];

        unsafe {
            let bmp = (self.bitmap_create_ex)(
                width,
                height,
                FPDF_BITMAP_BGRA,
                pixels.as_mut_ptr() as *mut c_void,
                stride,
            );
            if bmp.is_null() {
                return Err("FPDFBitmap_CreateEx returned null".to_string());
            }
            (self.render_page_bitmap)(
                bmp,
                page,
                0,
                0,
                width,
                height,
                0,
                FPDF_ANNOT | FPDF_PRINTING,
            );
            (self.bitmap_destroy)(bmp);
        }

        Ok(pixels)
    }
}

impl Drop for PdfiumApi {
    fn drop(&mut self) {
        unsafe {
            (self.destroy_library)();
        }
    }
}

struct BufferedFileStream {
    file: File,
    file_len: u64,
    buf: Vec<u8>,
    buf_start: u64,
    buf_len: usize,
}

enum DocBacking {
    Memory(#[allow(dead_code)] Box<[u8]>),
    Stream {
        _access: Box<FpdfFileAccess>,
        _stream: Box<BufferedFileStream>,
    },
}

pub struct PdfiumDocHandle {
    pub raw: FpdfDocument,
    _backing: DocBacking,
}

impl PdfiumDocHandle {
    pub fn is_streaming(&self) -> bool {
        matches!(self._backing, DocBacking::Stream { .. })
    }
}

unsafe extern "C" fn write_file_block(
    self_ptr: *mut FpdfFileWrite,
    data: *const c_void,
    size: c_ulong,
) -> c_int {
    if self_ptr.is_null() {
        return 0;
    }
    let custom = &mut *(self_ptr as *mut CustomFileWrite);
    if size == 0 {
        return 1;
    }
    if data.is_null() || custom.writer.is_null() {
        custom.error = Some("Null buffer in WriteBlock".to_string());
        return 0;
    }
    let bytes = std::slice::from_raw_parts(data as *const u8, size as usize);
    match (*custom.writer).write_all(bytes) {
        Ok(()) => 1,
        Err(e) => {
            custom.error = Some(e.to_string());
            0
        }
    }
}

unsafe extern "C" fn read_file_block(
    param: *mut c_void,
    position: c_ulong,
    p_buf: *mut u8,
    size: c_ulong,
) -> c_int {
    if param.is_null() || p_buf.is_null() {
        return 0;
    }
    let stream = &mut *(param as *mut BufferedFileStream);
    let req_len = size as usize;
    if req_len == 0 {
        return 1;
    }
    let pos = position as u64;
    if pos.saturating_add(req_len as u64) > stream.file_len {
        return 0;
    }
    let dst = std::slice::from_raw_parts_mut(p_buf, req_len);

    // Fast path 1: completely inside the 64 KiB read-ahead window (0 syscalls)
    if stream.buf_len > 0 && pos >= stream.buf_start {
        let rel = (pos - stream.buf_start) as usize;
        if rel + req_len <= stream.buf_len {
            dst.copy_from_slice(&stream.buf[rel..rel + req_len]);
            return 1;
        }
    }

    // Fast path 2: large read (>= 64 KiB) goes straight to caller buffer via OS page cache
    if req_len >= stream.buf.len() {
        let mut out = dst;
        let mut offset = pos;
        while !out.is_empty() {
            match stream.file.seek_read(out, offset) {
                Ok(0) => return 0,
                Ok(n) => {
                    offset += n as u64;
                    out = &mut out[n..];
                }
                Err(_) => return 0,
            }
        }
        return 1;
    }

    // Refill 64 KiB read-ahead window starting at `pos`
    let to_read = (stream.file_len - pos).min(stream.buf.len() as u64) as usize;
    let mut filled = 0usize;
    while filled < to_read {
        match stream.file.seek_read(&mut stream.buf[filled..to_read], pos + filled as u64) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(_) => {
                stream.buf_len = 0;
                return 0;
            }
        }
    }
    if filled < req_len {
        stream.buf_len = 0;
        return 0;
    }
    stream.buf_start = pos;
    stream.buf_len = filled;
    dst.copy_from_slice(&stream.buf[..req_len]);
    1
}

fn resolve_pdfium_dll() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join("pdfium.dll");
            if candidate.exists() {
                return Ok(candidate);
            }
            if let Some(root) = dir.ancestors().nth(2) {
                let dev_candidate = root
                    .join("third_party")
                    .join("pdfium")
                    .join("bin")
                    .join("pdfium.dll");
                if dev_candidate.exists() {
                    return Ok(dev_candidate);
                }
            }
        }
    }

    let cwd_candidate = PathBuf::from("third_party/pdfium/bin/pdfium.dll");
    if cwd_candidate.exists() {
        return Ok(cwd_candidate);
    }

    Err("Could not locate pdfium.dll next to AtomPDF.exe or in third_party/pdfium/bin/".to_string())
}

/// Merges fragmented per-word/per-glyph PDFium text rects on the same visual line into
/// continuous, uniform-height line strips (Drawboard PDF style) for both smooth text selection
/// and clean ISO `QuadPoints` highlights.
fn merge_line_segments(segments: Vec<(NormRect, [f32; 4])>) -> Vec<(NormRect, [f32; 4])> {
    if segments.len() <= 1 {
        return segments;
    }

    let mut out: Vec<(NormRect, [f32; 4])> = Vec::with_capacity(segments.len());
    for (nr, pdf) in segments {
        if let Some((cur_nr, cur_pdf)) = out.last_mut() {
            let h_cur = (cur_nr.bottom - cur_nr.top).max(1e-4);
            let h_next = (nr.bottom - nr.top).max(1e-4);
            let h_max = h_cur.max(h_next);
            let h_min = h_cur.min(h_next);

            let cy_cur = (cur_nr.top + cur_nr.bottom) * 0.5;
            let cy_next = (nr.top + nr.bottom) * 0.5;
            let y_overlap = cur_nr.bottom.min(nr.bottom) - cur_nr.top.max(nr.top);

            let same_row = (cy_cur - cy_next).abs() <= 0.55 * h_max
                || y_overlap >= 0.35 * h_min;

            // Keep multi-column layouts separate if there is a wide column gutter
            let gap_x = (nr.left - cur_nr.right).max(cur_nr.left - nr.right);
            let same_line = same_row && gap_x <= 5.0 * h_max;

            if same_line {
                cur_nr.left = cur_nr.left.min(nr.left);
                cur_nr.right = cur_nr.right.max(nr.right);
                cur_nr.top = cur_nr.top.min(nr.top);
                cur_nr.bottom = cur_nr.bottom.max(nr.bottom);

                cur_pdf[0] = cur_pdf[0].min(pdf[0]); // xl
                cur_pdf[1] = cur_pdf[1].max(pdf[1]); // yt
                cur_pdf[2] = cur_pdf[2].max(pdf[2]); // xr
                cur_pdf[3] = cur_pdf[3].min(pdf[3]); // yb
                continue;
            }
        }
        out.push((nr, pdf));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_line_segments_unifies_same_row_and_keeps_separate_lines() {
        let r1 = (
            NormRect { left: 0.10, top: 0.20, right: 0.18, bottom: 0.22 },
            [60.0, 620.0, 108.0, 604.0],
        );
        let r2 = (
            NormRect { left: 0.19, top: 0.198, right: 0.35, bottom: 0.222 },
            [114.0, 622.0, 210.0, 602.0],
        );
        let r3_next_line = (
            NormRect { left: 0.10, top: 0.24, right: 0.25, bottom: 0.26 },
            [60.0, 590.0, 150.0, 574.0],
        );
        let merged = merge_line_segments(vec![r1, r2, r3_next_line]);
        assert_eq!(merged.len(), 2);
        assert!((merged[0].0.left - 0.10).abs() < 1e-5);
        assert!((merged[0].0.right - 0.35).abs() < 1e-5);
        assert!((merged[0].0.top - 0.198).abs() < 1e-5);
        assert!((merged[0].0.bottom - 0.222).abs() < 1e-5);
        assert!((merged[1].0.top - 0.24).abs() < 1e-5);
    }
}
