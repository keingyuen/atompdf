//! Lightweight, dependency-free Sumatra-style reading session persistence.
//! Stores theme, smooth-scroll physics tuning, open tabs, and per-file reading positions
//! in `%LOCALAPPDATA%\AtomPDF\session.txt` via atomic write-and-rename.

use crate::pdf_engine::PageLayoutMode;
use crate::scroll_physics::{ScrollParams, ScrollPreset};
use crate::theme::{PagePaper, ThemeMode};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct FileBookmark {
    pub scroll_y_unscaled: f64,
    pub zoom: f64,
}

#[derive(Debug, Clone)]
pub struct SavedSession {
    pub theme: ThemeMode,
    pub page_paper: PagePaper,
    pub layout_mode: PageLayoutMode,
    pub show_fps: bool,
    pub outline_open: bool,
    pub scroll_params: ScrollParams,
    pub open_tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub recent_files: Vec<PathBuf>,
    pub pinned_files: Vec<String>,
    pub file_positions: HashMap<String, FileBookmark>,
}

impl Default for SavedSession {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Light,
            page_paper: PagePaper::White,
            layout_mode: PageLayoutMode::Single,
            show_fps: false,
            outline_open: false,
            scroll_params: ScrollParams::default(),
            open_tabs: Vec::new(),
            active_tab: 0,
            recent_files: Vec::new(),
            pinned_files: Vec::new(),
            file_positions: HashMap::new(),
        }
    }
}

fn portable_session_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if dir.join("atompdf-portable.txt").exists() || dir.join("portable.txt").exists() {
        return Some(dir.join("session.txt"));
    }
    None
}

fn session_path() -> Option<PathBuf> {
    if let Some(p) = portable_session_path() {
        return Some(p);
    }
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("AtomPDF").join("session.txt"))
}

fn legacy_session_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("KeiPDF").join("session.txt"))
}

pub fn normalize_path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl SavedSession {
    pub fn load() -> Self {
        let mut s = Self::default();
        let Some(path) = session_path() else {
            return s;
        };
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => match legacy_session_path().and_then(|p| fs::read_to_string(p).ok()) {
                Some(c) => c,
                None => return s,
            },
        };

        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k {
                "theme" => {
                    s.theme = match v {
                        "warm" => ThemeMode::WarmPaper,
                        "dark" => ThemeMode::Dark,
                        "darker" => ThemeMode::Darker,
                        _ => ThemeMode::Light,
                    };
                }
                "page_paper" => {
                    s.page_paper = match v {
                        "ivory" => PagePaper::Ivory,
                        _ => PagePaper::White,
                    };
                }
                "layout" => {
                    s.layout_mode = match v {
                        "facing" => PageLayoutMode::Facing,
                        "book" => PageLayoutMode::Book,
                        _ => PageLayoutMode::Single,
                    };
                }
                "show_fps" => s.show_fps = v == "1",
                "outline_open" => s.outline_open = v == "1",
                "preset" => {
                    let preset = match v {
                        "ultra" => ScrollPreset::UltraGlide,
                        "snappy" => ScrollPreset::SnappySumatra,
                        "off" => ScrollPreset::Off,
                        _ => ScrollPreset::DrawboardSilky,
                    };
                    s.scroll_params = preset.params();
                }
                "wheel_smooth_s" => {
                    if let Ok(x) = v.parse::<f64>() {
                        s.scroll_params.wheel_smooth_s = x.clamp(0.0, 0.30);
                    }
                }
                "wheel_step_dips" => {
                    if let Ok(x) = v.parse::<f64>() {
                        s.scroll_params.wheel_step_dips = x.clamp(40.0, 260.0);
                    }
                }
                "touchpad_gain" => {
                    if let Ok(x) = v.parse::<f64>() {
                        s.scroll_params.touchpad_gain = x.clamp(0.4, 2.5);
                    }
                }
                "active_tab" => {
                    if let Ok(x) = v.parse::<usize>() {
                        s.active_tab = x;
                    }
                }
                "tab" => {
                    let p = PathBuf::from(v);
                    if p.exists() && s.open_tabs.len() < 16 {
                        s.open_tabs.push(p);
                    }
                }
                "recent" => {
                    let p = PathBuf::from(v);
                    if p.exists() && s.recent_files.len() < 25 {
                        let key = normalize_path_key(&p);
                        if !s.recent_files.iter().any(|x| normalize_path_key(x) == key) {
                            s.recent_files.push(p);
                        }
                    }
                }
                "pinned" => {
                    let key = v.to_lowercase();
                    if !key.is_empty() && !s.pinned_files.contains(&key) {
                        s.pinned_files.push(key);
                    }
                }
                "file" => {
                    // format: scroll_y|zoom|path
                    let mut parts = v.splitn(3, '|');
                    if let (Some(ys), Some(zs), Some(ps)) =
                        (parts.next(), parts.next(), parts.next())
                    {
                        if let (Ok(y), Ok(z)) = (ys.parse::<f64>(), zs.parse::<f64>()) {
                            s.file_positions.insert(
                                ps.to_lowercase(),
                                FileBookmark {
                                    scroll_y_unscaled: y.max(0.0),
                                    zoom: z.clamp(0.2, 8.0),
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        // Backfill recent_files from open_tabs / file_positions for existing sessions
        if s.recent_files.is_empty() {
            let tabs_copy = s.open_tabs.clone();
            for p in &tabs_copy {
                s.push_recent_unique(p);
            }
            let keys_copy: Vec<String> = s.file_positions.keys().cloned().collect();
            for k in &keys_copy {
                let p = PathBuf::from(k);
                if p.exists() {
                    s.push_recent_unique(&p);
                }
            }
        }
        // Keep pinned documents grouped at the top of Recently Opened
        s.reorder_pinned_first();
        s
    }

    fn reorder_pinned_first(&mut self) {
        let mut pinned = Vec::new();
        let mut unpinned = Vec::new();
        for p in self.recent_files.drain(..) {
            let key = normalize_path_key(&p);
            if self.pinned_files.iter().any(|k| k == &key) {
                pinned.push(p);
            } else {
                unpinned.push(p);
            }
        }
        self.recent_files = pinned;
        self.recent_files.extend(unpinned);
    }

    pub fn toggle_pin(&mut self, path: &Path) -> bool {
        let key = normalize_path_key(path);
        if let Some(pos) = self.pinned_files.iter().position(|k| k == &key) {
            self.pinned_files.remove(pos);
            self.reorder_pinned_first();
            false
        } else {
            self.pinned_files.insert(0, key.clone());
            self.recent_files.retain(|p| normalize_path_key(p) != key);
            self.recent_files.insert(0, path.to_path_buf());
            self.reorder_pinned_first();
            true
        }
    }

    pub fn remove_recent(&mut self, idx: usize) -> Option<PathBuf> {
        if idx >= self.recent_files.len() {
            return None;
        }
        let removed = self.recent_files.remove(idx);
        let key = normalize_path_key(&removed);
        self.pinned_files.retain(|k| k != &key);
        Some(removed)
    }

    fn push_recent_unique(&mut self, path: &Path) {
        if self.recent_files.len() >= 25 {
            return;
        }
        let key = normalize_path_key(path);
        if !self.recent_files.iter().any(|p| normalize_path_key(p) == key) {
            self.recent_files.push(path.to_path_buf());
        }
    }

    pub fn touch_recent(&mut self, path: &Path) {
        let key = normalize_path_key(path);
        let is_pin = self.pinned_files.iter().any(|k| k == &key);
        self.recent_files.retain(|p| normalize_path_key(p) != key);
        if is_pin {
            self.recent_files.insert(0, path.to_path_buf());
        } else {
            let insert_at = self
                .recent_files
                .iter()
                .take_while(|p| {
                    let k = normalize_path_key(p);
                    self.pinned_files.iter().any(|pk| pk == &k)
                })
                .count();
            self.recent_files.insert(insert_at, path.to_path_buf());
        }
        while self.recent_files.len() > 25 {
            if let Some(pos) = self.recent_files.iter().rposition(|p| {
                let k = normalize_path_key(p);
                !self.pinned_files.iter().any(|pk| pk == &k)
            }) {
                self.recent_files.remove(pos);
            } else {
                break;
            }
        }
    }

    pub fn save(&self) {
        let Some(path) = session_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }

        let theme_s = match self.theme {
            ThemeMode::Light => "light",
            ThemeMode::WarmPaper => "warm",
            ThemeMode::Dark => "dark",
            ThemeMode::Darker => "darker",
        };
        let preset_s = match self.scroll_params.preset {
            ScrollPreset::DrawboardSilky => "silky",
            ScrollPreset::UltraGlide => "ultra",
            ScrollPreset::SnappySumatra => "snappy",
            ScrollPreset::Off => "off",
        };

        let mut out = String::with_capacity(2048);
        out.push_str("# AtomPDF reading session\n");
        out.push_str(&format!("theme={theme_s}\n"));
        let paper_s = match self.page_paper {
            PagePaper::White => "white",
            PagePaper::Ivory => "ivory",
        };
        out.push_str(&format!("page_paper={paper_s}\n"));
        let layout_s = match self.layout_mode {
            PageLayoutMode::Single => "single",
            PageLayoutMode::Facing => "facing",
            PageLayoutMode::Book => "book",
        };
        out.push_str(&format!("layout={layout_s}\n"));
        out.push_str(&format!("show_fps={}\n", if self.show_fps { 1 } else { 0 }));
        out.push_str(&format!("outline_open={}\n", if self.outline_open { 1 } else { 0 }));
        out.push_str(&format!("preset={preset_s}\n"));
        out.push_str(&format!("wheel_smooth_s={:.4}\n", self.scroll_params.wheel_smooth_s));
        out.push_str(&format!("wheel_step_dips={:.2}\n", self.scroll_params.wheel_step_dips));
        out.push_str(&format!("touchpad_gain={:.3}\n", self.scroll_params.touchpad_gain));
        out.push_str(&format!("active_tab={}\n", self.active_tab));

        for p in &self.open_tabs {
            out.push_str(&format!("tab={}\n", p.display()));
        }
        for p in self.recent_files.iter().take(25) {
            out.push_str(&format!("recent={}\n", p.display()));
        }
        for k in &self.pinned_files {
            out.push_str(&format!("pinned={k}\n"));
        }

        // Keep up to 64 recent file positions
        for (k, bm) in self.file_positions.iter().take(64) {
            out.push_str(&format!(
                "file={:.2}|{:.4}|{}\n",
                bm.scroll_y_unscaled, bm.zoom, k
            ));
        }

        let tmp = path.with_extension("tmp");
        if fs::write(&tmp, out).is_ok() {
            let _ = fs::rename(&tmp, &path).or_else(|_| fs::copy(&tmp, &path).map(|_| ()));
            let _ = fs::remove_file(&tmp);
        }
    }
}
