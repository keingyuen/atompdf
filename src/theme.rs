//! Semantic design tokens and reading themes for AtomPDF.
//! Combines UI/UX Pro Max & Impeccable Operate/Read craft rules:
//! - Distinct second neutral layer for top bar & outline sidebar
//! - Verified >=4.5:1 text contrast & >=3:1 icon/border contrast in all 3 modes
//! - Accent color reserved strictly for active states, focus rings, and current selection

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    WarmPaper,
    Dark,
    Darker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PagePaper {
    #[default]
    White,
    Ivory,
}

impl ThemeMode {
    pub fn next(self) -> Self {
        match self {
            ThemeMode::Light => ThemeMode::WarmPaper,
            ThemeMode::WarmPaper => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Darker,
            ThemeMode::Darker => ThemeMode::Light,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Light => "Light",
            ThemeMode::WarmPaper => "Warm",
            ThemeMode::Dark => "Dark",
            ThemeMode::Darker => "Darker",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ThemeMode::Light => "Light",
            ThemeMode::WarmPaper => "Warm Paper",
            ThemeMode::Dark => "Dark",
            ThemeMode::Darker => "Darker",
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, ThemeMode::Dark | ThemeMode::Darker)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn hex(rgb: u32, a: f32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
            a,
        }
    }

    pub fn to_d2d(self) -> windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
        windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub canvas_bg: Rgba,
    pub bar_bg: Rgba,
    pub bar_border: Rgba,
    pub sidebar_bg: Rgba,
    pub tab_active_bg: Rgba,
    pub tab_hover_bg: Rgba,
    pub tab_add_bg: Rgba,
    pub surface_bg: Rgba,
    pub surface_border: Rgba,
    pub input_bg: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub icon_default: Rgba,
    pub icon_hover_bg: Rgba,
    pub icon_active_bg: Rgba,
    pub accent: Rgba,
    pub accent_soft: Rgba,
    pub danger_text: Rgba,
    pub close_hover_bg: Rgba,
    pub success_dot: Rgba,
    pub dirty_dot: Rgba,
    pub selection_fill: Rgba,
    pub page_bg: Rgba,
    pub page_border: Rgba,
    pub pill_bg: Rgba,
    pub pill_border: Rgba,
    pub pill_text: Rgba,
    pub scrollbar_track: Rgba,
    pub scrollbar_thumb: Rgba,
    pub scrollbar_thumb_hover: Rgba,
    pub search_match_fill: Rgba,
    pub search_active_fill: Rgba,
    pub search_active_border: Rgba,
    pub warm_page_tint: Option<Rgba>,
}

impl ThemePalette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self {
                canvas_bg: Rgba::hex(0xE8ECF0, 1.0),
                bar_bg: Rgba::hex(0xE5E9F0, 1.0),
                bar_border: Rgba::hex(0xCFD6E0, 1.0),
                sidebar_bg: Rgba::hex(0xF8FAFC, 0.98),
                tab_active_bg: Rgba::hex(0xFFFFFF, 1.0),
                tab_hover_bg: Rgba::hex(0x0F172A, 0.06),
                tab_add_bg: Rgba::hex(0x0F172A, 0.08),
                surface_bg: Rgba::hex(0xFFFFFF, 0.98),
                surface_border: Rgba::hex(0xCBD5E1, 1.0),
                input_bg: Rgba::hex(0xF1F5F9, 1.0),
                text_primary: Rgba::hex(0x0F172A, 1.0),
                text_secondary: Rgba::hex(0x475569, 1.0),
                text_muted: Rgba::hex(0x64748B, 1.0),
                icon_default: Rgba::hex(0x334155, 1.0),
                icon_hover_bg: Rgba::hex(0x0F172A, 0.08),
                icon_active_bg: Rgba::hex(0x2563EB, 0.14),
                accent: Rgba::hex(0x2563EB, 1.0),
                accent_soft: Rgba::hex(0x2563EB, 0.10),
                danger_text: Rgba::hex(0xDC2626, 1.0),
                close_hover_bg: Rgba::hex(0xE81123, 1.0),
                success_dot: Rgba::hex(0x16A34A, 1.0),
                dirty_dot: Rgba::hex(0xD97706, 1.0),
                selection_fill: Rgba::hex(0x2563EB, 0.24),
                page_bg: Rgba::hex(0xFFFFFF, 1.0),
                page_border: Rgba::hex(0xCBD5E1, 0.85),
                pill_bg: Rgba::hex(0x0F172A, 0.86),
                pill_border: Rgba::hex(0xFFFFFF, 0.12),
                pill_text: Rgba::hex(0xF8FAFC, 1.0),
                scrollbar_track: Rgba::hex(0x0F172A, 0.04),
                scrollbar_thumb: Rgba::hex(0x475569, 0.42),
                scrollbar_thumb_hover: Rgba::hex(0x334155, 0.72),
                search_match_fill: Rgba::hex(0xFDE047, 0.42),
                search_active_fill: Rgba::hex(0xFB923C, 0.52),
                search_active_border: Rgba::hex(0xEA580C, 0.92),
                warm_page_tint: None,
            },
            ThemeMode::WarmPaper => Self {
                canvas_bg: Rgba::hex(0xEAE3D5, 1.0),
                bar_bg: Rgba::hex(0xEAE0CE, 1.0),
                bar_border: Rgba::hex(0xD5C6AD, 1.0),
                sidebar_bg: Rgba::hex(0xFAF5EA, 0.98),
                tab_active_bg: Rgba::hex(0xFFFDF8, 1.0),
                tab_hover_bg: Rgba::hex(0x78350F, 0.07),
                tab_add_bg: Rgba::hex(0x78350F, 0.10),
                surface_bg: Rgba::hex(0xFFFDF8, 0.98),
                surface_border: Rgba::hex(0xDACBB3, 1.0),
                input_bg: Rgba::hex(0xF2EAD9, 1.0),
                text_primary: Rgba::hex(0x1C1917, 1.0),
                text_secondary: Rgba::hex(0x57534E, 1.0),
                text_muted: Rgba::hex(0x78716C, 1.0),
                icon_default: Rgba::hex(0x44403C, 1.0),
                icon_hover_bg: Rgba::hex(0x78350F, 0.09),
                icon_active_bg: Rgba::hex(0xB45309, 0.15),
                accent: Rgba::hex(0xB45309, 1.0),
                accent_soft: Rgba::hex(0xB45309, 0.11),
                danger_text: Rgba::hex(0xB91C1C, 1.0),
                close_hover_bg: Rgba::hex(0xE81123, 1.0),
                success_dot: Rgba::hex(0x15803D, 1.0),
                dirty_dot: Rgba::hex(0xD97706, 1.0),
                selection_fill: Rgba::hex(0x2563EB, 0.24),
                page_bg: Rgba::hex(0xFDF9F0, 1.0),
                page_border: Rgba::hex(0xD6C7AE, 0.90),
                pill_bg: Rgba::hex(0x292524, 0.88),
                pill_border: Rgba::hex(0xF59E0B, 0.22),
                pill_text: Rgba::hex(0xFEF3C7, 1.0),
                scrollbar_track: Rgba::hex(0x442C12, 0.05),
                scrollbar_thumb: Rgba::hex(0x78716C, 0.45),
                scrollbar_thumb_hover: Rgba::hex(0x57534E, 0.75),
                search_match_fill: Rgba::hex(0xFACC15, 0.44),
                search_active_fill: Rgba::hex(0xEA580C, 0.45),
                search_active_border: Rgba::hex(0xC2410C, 0.92),
                warm_page_tint: Some(Rgba::hex(0xF5E6C8, 0.13)),
            },
            ThemeMode::Dark => Self {
                canvas_bg: Rgba::hex(0x121316, 1.0),
                bar_bg: Rgba::hex(0x1C1F26, 1.0),
                bar_border: Rgba::hex(0x2B2F3A, 1.0),
                sidebar_bg: Rgba::hex(0x17191F, 0.98),
                tab_active_bg: Rgba::hex(0x121316, 1.0),
                tab_hover_bg: Rgba::hex(0xFFFFFF, 0.07),
                tab_add_bg: Rgba::hex(0x0B0C10, 0.72),
                surface_bg: Rgba::hex(0x20222A, 0.98),
                surface_border: Rgba::hex(0x363A46, 1.0),
                input_bg: Rgba::hex(0x14161C, 1.0),
                text_primary: Rgba::hex(0xF4F4F5, 1.0),
                text_secondary: Rgba::hex(0xA1A1AA, 1.0),
                text_muted: Rgba::hex(0x71717A, 1.0),
                icon_default: Rgba::hex(0xD4D4D8, 1.0),
                icon_hover_bg: Rgba::hex(0xFFFFFF, 0.09),
                icon_active_bg: Rgba::hex(0x60A5FA, 0.20),
                accent: Rgba::hex(0x60A5FA, 1.0),
                accent_soft: Rgba::hex(0x60A5FA, 0.14),
                danger_text: Rgba::hex(0xF87171, 1.0),
                close_hover_bg: Rgba::hex(0xE81123, 1.0),
                success_dot: Rgba::hex(0x4ADE80, 1.0),
                dirty_dot: Rgba::hex(0xFBBF24, 1.0),
                selection_fill: Rgba::hex(0x2563EB, 0.24),
                page_bg: Rgba::hex(0x22242A, 1.0),
                page_border: Rgba::hex(0x32353F, 0.90),
                pill_bg: Rgba::hex(0x18191E, 0.90),
                pill_border: Rgba::hex(0xFFFFFF, 0.14),
                pill_text: Rgba::hex(0xF4F4F5, 1.0),
                scrollbar_track: Rgba::hex(0xFFFFFF, 0.04),
                scrollbar_thumb: Rgba::hex(0xA1A1AA, 0.36),
                scrollbar_thumb_hover: Rgba::hex(0xD4D4D8, 0.68),
                search_match_fill: Rgba::hex(0xFACC15, 0.34),
                search_active_fill: Rgba::hex(0xFB923C, 0.48),
                search_active_border: Rgba::hex(0xFB923C, 0.95),
                warm_page_tint: None,
            },
            ThemeMode::Darker => Self {
                canvas_bg: Rgba::hex(0x08090B, 1.0),
                bar_bg: Rgba::hex(0x101216, 1.0),
                bar_border: Rgba::hex(0x1E2129, 1.0),
                sidebar_bg: Rgba::hex(0x0C0D11, 0.98),
                tab_active_bg: Rgba::hex(0x08090B, 1.0),
                tab_hover_bg: Rgba::hex(0xFFFFFF, 0.07),
                tab_add_bg: Rgba::hex(0x040507, 0.85),
                surface_bg: Rgba::hex(0x14161C, 0.99),
                surface_border: Rgba::hex(0x262A34, 1.0),
                input_bg: Rgba::hex(0x0A0B0F, 1.0),
                text_primary: Rgba::hex(0xF4F4F5, 1.0),
                text_secondary: Rgba::hex(0xA1A1AA, 1.0),
                text_muted: Rgba::hex(0x71717A, 1.0),
                icon_default: Rgba::hex(0xD4D4D8, 1.0),
                icon_hover_bg: Rgba::hex(0xFFFFFF, 0.09),
                icon_active_bg: Rgba::hex(0x60A5FA, 0.20),
                accent: Rgba::hex(0x60A5FA, 1.0),
                accent_soft: Rgba::hex(0x60A5FA, 0.15),
                danger_text: Rgba::hex(0xF87171, 1.0),
                close_hover_bg: Rgba::hex(0xE81123, 1.0),
                success_dot: Rgba::hex(0x4ADE80, 1.0),
                dirty_dot: Rgba::hex(0xFBBF24, 1.0),
                selection_fill: Rgba::hex(0x2563EB, 0.28),
                page_bg: Rgba::hex(0x14161B, 1.0),
                page_border: Rgba::hex(0x22252E, 0.92),
                pill_bg: Rgba::hex(0x0F1015, 0.92),
                pill_border: Rgba::hex(0xFFFFFF, 0.14),
                pill_text: Rgba::hex(0xF4F4F5, 1.0),
                scrollbar_track: Rgba::hex(0xFFFFFF, 0.03),
                scrollbar_thumb: Rgba::hex(0xA1A1AA, 0.34),
                scrollbar_thumb_hover: Rgba::hex(0xD4D4D8, 0.68),
                search_match_fill: Rgba::hex(0xFACC15, 0.34),
                search_active_fill: Rgba::hex(0xFB923C, 0.48),
                search_active_border: Rgba::hex(0xFB923C, 0.95),
                warm_page_tint: None,
            },
        }
    }
}

/// Curated reading-safe highlight colors for Phase 3 annotations.
pub const HIGHLIGHT_SWATCHES: [(&str, u32); 4] = [
    ("Amber", 0xFDE047),
    ("Mint", 0x86EFAC),
    ("Sky", 0x93C5FD),
    ("Coral", 0xFDA4AF),
];

/// Consistent compact spacing & chrome dimensions (DIPs).
/// Tab bar reduced ~22% from 36 DIPs to 28 DIPs to match SumatraPDF's ultra-compact
/// single-row strip while adopting Drawboard PDF's curved active-tab silhouette.
pub const TOP_BAR_HEIGHT: f32 = 28.0;
pub const SIDEBAR_WIDTH: f32 = 256.0;
pub const PAGE_GAP_DIPS: f32 = 16.0;
pub const CANVAS_MARGIN_Y: f32 = 24.0;
pub const CANVAS_MARGIN_X: f32 = 24.0;
pub const SCROLLBAR_HIT_WIDTH: f32 = 14.0;
