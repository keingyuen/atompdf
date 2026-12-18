//! 120Hz physics-based smooth scroll, cursor-anchored zoom, and 2D inertial panning engine.
//!
//! Design tuned against Drawboard PDF & Windows 11 120Hz displays:
//! - DirectManipulation (Precision Touchpad / Touch): Windows OS-native 1:1 tracking and
//!   gradual coasting inertia, passed through an ultra-tight 13ms C¹ critically-damped
//!   micro-follower so 60-100Hz HID polling & timer ticks become pure 120.0Hz sub-pixel silk
//!   with zero overshoot and zero stutter on slow, light scrolls.
//! - High-res / sub-notch WM_MOUSEWHEEL (Precision mice / fallback touchpad): C¹ micro-spring
//!   during active tracking + seamless velocity-preserving FreeInertia coasting on fast flicks.
//! - Stepped mouse wheels (discrete 120-unit notches): analytic critically-damped spring with
//!   adaptive rapid-flick velocity boost and gentle flywheel glide elongation.

use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollPreset {
    DrawboardSilky,
    UltraGlide,
    SnappySumatra,
    Off,
}

impl ScrollPreset {
    pub fn label(self) -> &'static str {
        match self {
            ScrollPreset::DrawboardSilky => "Silky",
            ScrollPreset::UltraGlide => "Ultra",
            ScrollPreset::SnappySumatra => "Snappy",
            ScrollPreset::Off => "Off",
        }
    }

    pub fn params(self) -> ScrollParams {
        match self {
            ScrollPreset::DrawboardSilky => ScrollParams {
                preset: self,
                wheel_smooth_s: 0.140,
                wheel_step_dips: 118.0,
                touchpad_gain: 1.00,
                zoom_smooth_s: 0.085,
                pan_friction: 2.25,
                adaptive_accel: true,
                overscroll_enabled: true,
            },
            ScrollPreset::UltraGlide => ScrollParams {
                preset: self,
                wheel_smooth_s: 0.205,
                wheel_step_dips: 142.0,
                touchpad_gain: 1.12,
                zoom_smooth_s: 0.110,
                pan_friction: 1.55,
                adaptive_accel: true,
                overscroll_enabled: true,
            },
            ScrollPreset::SnappySumatra => ScrollParams {
                preset: self,
                wheel_smooth_s: 0.055,
                wheel_step_dips: 105.0,
                touchpad_gain: 1.00,
                zoom_smooth_s: 0.045,
                pan_friction: 6.5,
                adaptive_accel: true,
                overscroll_enabled: false,
            },
            ScrollPreset::Off => ScrollParams {
                preset: self,
                wheel_smooth_s: 0.0,
                wheel_step_dips: 100.0,
                touchpad_gain: 1.00,
                zoom_smooth_s: 0.0,
                pan_friction: 40.0,
                adaptive_accel: false,
                overscroll_enabled: false,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ScrollParams {
    pub preset: ScrollPreset,
    /// Critically-damped spring time constant (seconds) for stepped mouse wheel.
    pub wheel_smooth_s: f64,
    /// Base DIPs scrolled per single standard wheel detent (120 units).
    pub wheel_step_dips: f64,
    /// Multiplier for Precision Touchpad deltas.
    pub touchpad_gain: f64,
    /// Log-space spring time constant (seconds) for smooth zoom.
    pub zoom_smooth_s: f64,
    /// Exponential decay friction (1/s) for 2D inertial throws & touchpad fallback coasting.
    pub pan_friction: f64,
    /// Speed up smoothly when spinning mouse wheel rapidly.
    pub adaptive_accel: bool,
    /// Gentle rubber-band overscroll at document top/bottom bounds.
    pub overscroll_enabled: bool,
}

impl Default for ScrollParams {
    fn default() -> Self {
        ScrollPreset::DrawboardSilky.params()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollMode {
    SpringTarget,
    FreeInertia,
    TouchpadFollow,
    DirectManipFollow,
}

pub struct ScrollEngine {
    pub params: ScrollParams,

    /// Current displayed top-left content offset in scaled DIPs.
    pub x: f64,
    pub y: f64,
    /// Target offset for spring-driven scroll & 120Hz micro-smoothing.
    pub target_x: f64,
    pub target_y: f64,
    /// Current velocity in DIPs/sec.
    pub vx: f64,
    pub vy: f64,

    /// Current zoom factor (1.0 = 100% at 96 DIPs per inch).
    pub zoom: f64,
    pub target_zoom: f64,
    zoom_log_vel: f64,
    /// Screen-space anchor inside viewport (DIPs) kept stationary while zooming.
    zoom_anchor_x: f64,
    zoom_anchor_y: f64,

    mode: ScrollMode,

    /// Adaptive wheel flick acceleration tracking.
    last_stepped_wheel_t: f64,
    wheel_burst_streak: f64,
    last_wheel_sign: f64,

    /// True when DirectManipulation is currently in OS-driven inertia coasting.
    dm_in_inertia: bool,

    /// Sticky high-resolution / sub-notch WM_MOUSEWHEEL stream tracking (prevents
    /// misclassifying a delta==120 touchpad packet as stepped mouse wheel & drives smooth coast).
    last_subnotch_t: f64,
    tp_samples: VecDeque<(f64, f64, f64)>,
    tp_coast_armed: bool,

    /// Panning drag state + recent pointer samples for flick throw velocity.
    panning: bool,
    pan_last_x: f64,
    pan_last_y: f64,
    pan_samples: VecDeque<(f64, f64, f64)>,

    /// Document bounds in scaled DIPs (computed each frame from doc layout & viewport).
    pub max_x: f64,
    pub max_y: f64,
    pub min_x: f64,

    /// Continuous keyboard scroll hold flags (smooth velocity ramp instead of key-repeat stutter).
    pub key_up: bool,
    pub key_down: bool,
    pub key_left: bool,
    pub key_right: bool,

    /// True while motion is still visually changing -> drives 120Hz VSync wakeup.
    pub animating: bool,
}

pub const MIN_ZOOM: f64 = 0.20;
pub const MAX_ZOOM: f64 = 8.00;

impl ScrollEngine {
    pub fn new() -> Self {
        Self {
            params: ScrollParams::default(),
            x: 0.0,
            y: 0.0,
            target_x: 0.0,
            target_y: 0.0,
            vx: 0.0,
            vy: 0.0,
            zoom: 1.0,
            target_zoom: 1.0,
            zoom_log_vel: 0.0,
            zoom_anchor_x: 0.0,
            zoom_anchor_y: 0.0,
            mode: ScrollMode::SpringTarget,
            last_stepped_wheel_t: -10.0,
            wheel_burst_streak: 0.0,
            last_wheel_sign: 0.0,
            dm_in_inertia: false,
            last_subnotch_t: -10.0,
            tp_samples: VecDeque::with_capacity(10),
            tp_coast_armed: false,
            panning: false,
            pan_last_x: 0.0,
            pan_last_y: 0.0,
            pan_samples: VecDeque::with_capacity(12),
            max_x: 0.0,
            max_y: 0.0,
            min_x: 0.0,
            key_up: false,
            key_down: false,
            key_left: false,
            key_right: false,
            animating: false,
        }
    }

    pub fn set_preset(&mut self, preset: ScrollPreset) {
        self.params = preset.params();
    }

    pub fn reset_for_new_document(&mut self, initial_zoom: f64) {
        let z = initial_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.x = 0.0;
        self.y = 0.0;
        self.target_x = 0.0;
        self.target_y = 0.0;
        self.vx = 0.0;
        self.vy = 0.0;
        self.zoom = z;
        self.target_zoom = z;
        self.zoom_log_vel = 0.0;
        self.mode = ScrollMode::SpringTarget;
        self.wheel_burst_streak = 0.0;
        self.tp_samples.clear();
        self.tp_coast_armed = false;
        self.animating = false;
    }

    pub fn update_bounds(
        &mut self,
        content_w_scaled: f64,
        content_h_scaled: f64,
        view_w: f64,
        view_h: f64,
    ) {
        if content_w_scaled <= view_w {
            let center_x = (content_w_scaled - view_w) * 0.5;
            self.min_x = center_x;
            self.max_x = center_x;
        } else {
            self.min_x = 0.0;
            self.max_x = (content_w_scaled - view_w).max(0.0);
        }
        self.max_y = (content_h_scaled - view_h).max(0.0);

        if (self.max_x - self.min_x).abs() < 0.5 {
            self.x = self.min_x;
            self.target_x = self.min_x;
            self.vx = 0.0;
        }
    }

    /// Handles `WM_MOUSEWHEEL` (vertical) or `WM_MOUSEHWHEEL` (horizontal).
    /// Cleanly separates stepped mouse wheel detents from high-res Precision Touchpad /
    /// smooth-wheel streams without ever dropping velocity mid-swipe!
    pub fn on_wheel(&mut self, delta_raw: i16, horizontal: bool, now_s: f64) {
        if delta_raw == 0 {
            return;
        }
        let abs_d = delta_raw.unsigned_abs() as i32;
        let is_multiple_120 = abs_d >= 120 && (abs_d % 120 == 0);
        let in_recent_highres = (now_s - self.last_subnotch_t) < 0.45;
        let is_stepped_mouse = is_multiple_120 && !in_recent_highres;

        if is_stepped_mouse {
            let notches = (delta_raw as f64) / 120.0;
            let sign = notches.signum();

            // Adaptive rapid-flick acceleration for stepped mouse wheel
            let boost = if self.params.adaptive_accel {
                let dt = now_s - self.last_stepped_wheel_t;
                if dt < 0.20 && sign == self.last_wheel_sign {
                    self.wheel_burst_streak = (self.wheel_burst_streak + 0.55).min(4.0);
                } else if dt > 0.36 || sign != self.last_wheel_sign {
                    self.wheel_burst_streak = 0.0;
                }
                1.0 + self.wheel_burst_streak * 0.52
            } else {
                1.0
            };
            self.last_stepped_wheel_t = now_s;
            self.last_wheel_sign = sign;
            self.tp_coast_armed = false;

            // Preserve existing velocity when switching from inertia/touchpad into stepped wheel
            if self.mode != ScrollMode::SpringTarget {
                self.target_x = self.x.clamp(self.min_x, self.max_x);
                self.target_y = self.y.clamp(0.0, self.max_y);
            }
            self.mode = ScrollMode::SpringTarget;

            let step = self.params.wheel_step_dips * boost;
            if horizontal {
                self.target_x = (self.target_x + notches * step).clamp(self.min_x, self.max_x);
            } else {
                // Positive WM_MOUSEWHEEL delta scrolls UP (decreases y)
                let dy = -notches * step;
                if self.params.overscroll_enabled {
                    let next = self.target_y + dy;
                    self.target_y = next.clamp(-36.0, self.max_y + 36.0);
                } else {
                    self.target_y = (self.target_y + dy).clamp(0.0, self.max_y);
                }
            }
        } else {
            // Precision Touchpad (WM_MOUSEWHEEL fallback) or high-res smooth mouse wheel:
            // Preserve velocity continuously through a C¹ critically-damped micro-spring!
            if !is_multiple_120 {
                self.last_subnotch_t = now_s;
            }
            if self.mode != ScrollMode::TouchpadFollow {
                self.target_x = self.x.clamp(self.min_x, self.max_x);
                self.target_y = self.y.clamp(0.0, self.max_y);
                self.tp_samples.clear();
            }
            self.mode = ScrollMode::TouchpadFollow;

            let dips = (delta_raw as f64 / 120.0) * 96.0 * self.params.touchpad_gain;
            let (dx, dy) = if horizontal { (dips, 0.0) } else { (0.0, -dips) };
            self.target_x = (self.target_x + dx).clamp(self.min_x, self.max_x);
            self.target_y = (self.target_y + dy).clamp(0.0, self.max_y);

            self.tp_samples.push_back((now_s, dx, dy));
            while let Some(&(t, _, _)) = self.tp_samples.front() {
                if now_s - t > 0.085 || self.tp_samples.len() > 10 {
                    self.tp_samples.pop_front();
                } else {
                    break;
                }
            }
            self.tp_coast_armed = true;
        }

        if self.params.wheel_smooth_s <= 0.001 {
            self.x = self.target_x.clamp(self.min_x, self.max_x);
            self.y = self.target_y.clamp(0.0, self.max_y);
            self.vx = 0.0;
            self.vy = 0.0;
            self.tp_coast_armed = false;
        }
        self.animating = true;
    }

    /// Direct delta injected by Windows DirectManipulation (Precision Touchpad / Touch).
    /// Accumulates into `target_x`/`target_y` and glides through an ultra-tight 13ms C¹
    /// micro-follower so 60-100Hz HID/OS ticks become silky continuous 120.0Hz sub-pixel
    /// motion while preserving 100% of native Windows DirectManipulation inertia!
    pub fn apply_direct_manipulation_delta(
        &mut self,
        dx_dips: f64,
        dy_dips: f64,
        scale_ratio: f64,
        anchor_x: f64,
        anchor_y: f64,
        in_inertia: bool,
    ) {
        self.tp_coast_armed = false;
        self.dm_in_inertia = in_inertia;
        if self.mode != ScrollMode::DirectManipFollow {
            self.target_x = self.x.clamp(self.min_x, self.max_x);
            self.target_y = self.y.clamp(0.0, self.max_y);
        }
        self.mode = ScrollMode::DirectManipFollow;

        // Apply pinch-to-zoom around cursor anchor identically to both current & target
        // so zoom remains 1:1 locked to fingers without rubbery lag.
        if (scale_ratio - 1.0).abs() > 1e-5 {
            let old_z = self.zoom.max(0.01);
            let new_z = (old_z * scale_ratio).clamp(MIN_ZOOM, MAX_ZOOM);
            let ratio = new_z / old_z;
            self.x = (self.x + anchor_x) * ratio - anchor_x;
            self.y = (self.y + anchor_y) * ratio - anchor_y;
            self.target_x = (self.target_x + anchor_x) * ratio - anchor_x;
            self.target_y = (self.target_y + anchor_y) * ratio - anchor_y;
            self.zoom = new_z;
            self.target_zoom = new_z;
            self.zoom_log_vel = 0.0;
        }

        let gain = self.params.touchpad_gain;
        let scaled_dx = dx_dips * gain;
        let scaled_dy = dy_dips * gain;

        self.target_x = (self.target_x - scaled_dx).clamp(self.min_x, self.max_x);
        self.target_y = (self.target_y - scaled_dy).clamp(0.0, self.max_y);

        // If smooth scrolling is explicitly Off, snap 1:1 immediately
        if self.params.wheel_smooth_s <= 0.001 {
            self.x = self.target_x;
            self.y = self.target_y;
            self.vx = 0.0;
            self.vy = 0.0;
        }
        self.animating = true;
    }

    /// Smooth cursor-anchored zoom (Ctrl + Wheel or +/- hotkeys).
    pub fn on_zoom_wheel(&mut self, delta_raw: i16, anchor_x: f64, anchor_y: f64) {
        if delta_raw == 0 {
            return;
        }
        let abs_d = delta_raw.unsigned_abs() as i32;
        let is_stepped = abs_d >= 120 && (abs_d % 120 == 0);
        let factor_per_notch = if is_stepped { 1.16_f64 } else { 1.24_f64 };
        let notches = (delta_raw as f64) / 120.0;
        let mult = factor_per_notch.powf(notches);

        self.zoom_anchor_x = anchor_x;
        self.zoom_anchor_y = anchor_y;
        self.target_zoom = (self.target_zoom * mult).clamp(MIN_ZOOM, MAX_ZOOM);

        if self.params.zoom_smooth_s <= 0.001 {
            self.apply_zoom_immediately(self.target_zoom, anchor_x, anchor_y);
        }
        self.animating = true;
    }

    pub fn set_target_zoom_centered(&mut self, new_zoom: f64, view_w: f64, view_h: f64) {
        self.zoom_anchor_x = view_w * 0.5;
        self.zoom_anchor_y = view_h * 0.5;
        self.target_zoom = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if self.params.zoom_smooth_s <= 0.001 {
            self.apply_zoom_immediately(self.target_zoom, self.zoom_anchor_x, self.zoom_anchor_y);
        }
        self.animating = true;
    }

    fn apply_zoom_immediately(&mut self, new_zoom: f64, anchor_x: f64, anchor_y: f64) {
        let old_z = self.zoom.max(0.01);
        let z = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = z / old_z;
        self.x = (self.x + anchor_x) * ratio - anchor_x;
        self.y = (self.y + anchor_y) * ratio - anchor_y;
        self.target_x = (self.target_x + anchor_x) * ratio - anchor_x;
        self.target_y = (self.target_y + anchor_y) * ratio - anchor_y;
        self.zoom = z;
        self.target_zoom = z;
        self.zoom_log_vel = 0.0;
    }

    /// Smoothly jump by a pixel offset (e.g., PageDown / PageUp / Space / Home / End).
    pub fn scroll_by_smooth(&mut self, dx: f64, dy: f64) {
        self.tp_coast_armed = false;
        if self.mode != ScrollMode::SpringTarget {
            self.target_x = self.x.clamp(self.min_x, self.max_x);
            self.target_y = self.y.clamp(0.0, self.max_y);
        }
        self.mode = ScrollMode::SpringTarget;
        self.target_x = (self.target_x + dx).clamp(self.min_x, self.max_x);
        self.target_y = (self.target_y + dy).clamp(0.0, self.max_y);
        if self.params.wheel_smooth_s <= 0.001 {
            self.x = self.target_x;
            self.y = self.target_y;
            self.vx = 0.0;
            self.vy = 0.0;
        }
        self.animating = true;
    }

    pub fn scroll_to_y_smooth(&mut self, y_target: f64) {
        self.tp_coast_armed = false;
        self.mode = ScrollMode::SpringTarget;
        self.target_y = y_target.clamp(0.0, self.max_y);
        if self.params.wheel_smooth_s <= 0.001 {
            self.y = self.target_y;
            self.vy = 0.0;
        }
        self.animating = true;
    }

    /// Smoothly follows scrollbar thumb scrubbing with a silky micro-spring
    /// so even dragging the scrollbar across 500 pages feels liquid at 120Hz!
    pub fn scroll_to_y_scrub(&mut self, y_pos: f64) {
        self.tp_coast_armed = false;
        self.mode = ScrollMode::DirectManipFollow;
        self.target_y = y_pos.clamp(0.0, self.max_y);
        if self.params.wheel_smooth_s <= 0.001 {
            self.y = self.target_y;
            self.vy = 0.0;
        }
        self.animating = true;
    }

    pub fn restore_state(&mut self, x: f64, y: f64, zoom: f64) {
        let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.zoom = z;
        self.target_zoom = z;
        self.zoom_log_vel = 0.0;
        self.x = x;
        self.target_x = x;
        self.y = y.max(0.0);
        self.target_y = y.max(0.0);
        self.vx = 0.0;
        self.vy = 0.0;
        self.mode = ScrollMode::SpringTarget;
        self.tp_samples.clear();
        self.tp_coast_armed = false;
        self.animating = false;
    }

    // --- 2D Hand Panning with Drawboard-Grade Gradual Flick Throw Inertia ---

    pub fn begin_pan(&mut self, screen_x: f64, screen_y: f64, now_s: f64) {
        self.panning = true;
        self.tp_coast_armed = false;
        self.pan_last_x = screen_x;
        self.pan_last_y = screen_y;
        self.vx = 0.0;
        self.vy = 0.0;
        self.pan_samples.clear();
        self.pan_samples.push_back((now_s, screen_x, screen_y));
        self.mode = ScrollMode::FreeInertia;
        self.animating = true;
    }

    pub fn update_pan(&mut self, screen_x: f64, screen_y: f64, now_s: f64) {
        if !self.panning {
            return;
        }
        let dx = screen_x - self.pan_last_x;
        let dy = screen_y - self.pan_last_y;
        self.pan_last_x = screen_x;
        self.pan_last_y = screen_y;

        self.x = (self.x - dx).clamp(self.min_x, self.max_x);
        self.y = (self.y - dy).clamp(0.0, self.max_y);
        self.target_x = self.x;
        self.target_y = self.y;

        self.pan_samples.push_back((now_s, screen_x, screen_y));
        while self.pan_samples.len() > 8 {
            self.pan_samples.pop_front();
        }
        self.animating = true;
    }

    pub fn end_pan(&mut self, now_s: f64) {
        if !self.panning {
            return;
        }
        self.panning = false;
        // Keep samples within the last 80ms to compute crisp release flick velocity
        while let Some(&(t, _, _)) = self.pan_samples.front() {
            if now_s - t > 0.080 && self.pan_samples.len() > 2 {
                self.pan_samples.pop_front();
            } else {
                break;
            }
        }
        if let (Some(&(t0, x0, y0)), Some(&(t1, x1, y1))) =
            (self.pan_samples.front(), self.pan_samples.back())
        {
            let dt = t1 - t0;
            if dt > 0.004 && (now_s - t1) < 0.065 {
                self.vx = (-(x1 - x0) / dt).clamp(-10_000.0, 10_000.0);
                self.vy = (-(y1 - y0) / dt).clamp(-10_000.0, 10_000.0);
                self.mode = ScrollMode::FreeInertia;
                self.animating = true;
                return;
            }
        }
        self.vx = 0.0;
        self.vy = 0.0;
    }

    pub fn is_panning(&self) -> bool {
        self.panning
    }

    /// True whenever any scroll or zoom motion is active (including slow, light scrolling!).
    /// Used by the GPU renderer to stay on fast hardware LINEAR filtering instead of heavy
    /// bicubic shaders that cause frame drops during slow scrolls.
    pub fn is_moving(&self) -> bool {
        self.animating
            || self.panning
            || self.vx.hypot(self.vy) > 0.5
            || (self.zoom - self.target_zoom).abs() > 1e-4
    }

    /// Advances all physics springs/inertia by `dt` seconds. Returns `true` if another frame is needed.
    pub fn step(&mut self, dt_raw: f64, now_s: f64) -> bool {
        let dt = dt_raw.clamp(0.0005, 0.030);
        let mut active = false;

        // 1. Continuous held-arrow / J-K smooth glide
        let key_dir_y = (self.key_down as i32 - self.key_up as i32) as f64;
        let key_dir_x = (self.key_right as i32 - self.key_left as i32) as f64;
        if key_dir_y != 0.0 || key_dir_x != 0.0 {
            let speed = 1350.0;
            self.tp_coast_armed = false;
            self.mode = ScrollMode::SpringTarget;
            self.target_y = (self.target_y + key_dir_y * speed * dt).clamp(0.0, self.max_y);
            self.target_x = (self.target_x + key_dir_x * speed * dt).clamp(self.min_x, self.max_x);
            active = true;
        }

        // 2. Smooth cursor-anchored log-space zoom spring
        let ln_cur = self.zoom.ln();
        let ln_tgt = self.target_zoom.ln();
        if (ln_cur - ln_tgt).abs() > 1e-4 || self.zoom_log_vel.abs() > 1e-4 {
            let old_z = self.zoom;
            if self.params.zoom_smooth_s <= 0.001 {
                self.zoom = self.target_zoom;
                self.zoom_log_vel = 0.0;
            } else {
                let (new_ln, new_v) = critically_damped_spring(
                    ln_cur,
                    ln_tgt,
                    self.zoom_log_vel,
                    self.params.zoom_smooth_s,
                    dt,
                );
                self.zoom = new_ln.exp().clamp(MIN_ZOOM, MAX_ZOOM);
                self.zoom_log_vel = new_v;
                active = true;
            }
            let ratio = self.zoom / old_z.max(0.01);
            let ax = self.zoom_anchor_x;
            let ay = self.zoom_anchor_y;
            self.x = (self.x + ax) * ratio - ax;
            self.y = (self.y + ay) * ratio - ay;
            self.target_x = (self.target_x + ax) * ratio - ax;
            self.target_y = (self.target_y + ay) * ratio - ay;
        } else if (self.zoom - self.target_zoom).abs() > 0.0 {
            self.zoom = self.target_zoom;
            self.zoom_log_vel = 0.0;
        }

        // 3. Gently pull overscroll targets back inside bounds
        if self.target_y < 0.0 {
            self.target_y *= (-14.0 * dt).exp();
            if self.target_y.abs() < 0.15 {
                self.target_y = 0.0;
            }
            active = true;
        } else if self.target_y > self.max_y {
            self.target_y = self.max_y + (self.target_y - self.max_y) * (-14.0 * dt).exp();
            if (self.target_y - self.max_y).abs() < 0.15 {
                self.target_y = self.max_y;
            }
            active = true;
        }

        // 4. Advance scroll translation according to active input mode
        if self.panning {
            active = true;
        } else {
            match self.mode {
                ScrollMode::SpringTarget => {
                    let base_st = self.params.wheel_smooth_s;
                    if base_st <= 0.001 {
                        self.x = self.target_x.clamp(self.min_x, self.max_x);
                        self.y = self.target_y.clamp(0.0, self.max_y);
                        self.vx = 0.0;
                        self.vy = 0.0;
                    } else {
                        // Gentle flywheel elongation during rapid mouse wheel spins -> longer silky coast!
                        let st = (base_st * (1.0 + self.wheel_burst_streak * 0.12)).min(0.26);
                        let (nx, nvx) =
                            critically_damped_spring(self.x, self.target_x, self.vx, st, dt);
                        let (ny, nvy) =
                            critically_damped_spring(self.y, self.target_y, self.vy, st, dt);
                        self.x = nx;
                        self.vx = nvx;
                        self.y = ny;
                        self.vy = nvy;

                        if (self.x - self.target_x).abs() > 0.02
                            || (self.y - self.target_y).abs() > 0.02
                            || self.vx.abs() > 0.4
                            || self.vy.abs() > 0.4
                        {
                            active = true;
                        } else {
                            self.x = self.target_x.clamp(self.min_x, self.max_x);
                            self.y = self.target_y.clamp(0.0, self.max_y);
                            self.vx = 0.0;
                            self.vy = 0.0;
                            self.wheel_burst_streak = 0.0;
                        }
                    }
                }
                ScrollMode::DirectManipFollow => {
                    // Ultra-low-latency C¹ critically-damped micro-follower:
                    // 17ms during finger-down tracking (near-zero lag, crisp catch),
                    // 24ms during OS inertia coasting (eliminates 64Hz/60Hz timer ripple
                    // completely -> pure liquid 120.0Hz sub-pixel deceleration!).
                    let st = if self.params.wheel_smooth_s <= 0.001 {
                        0.0
                    } else if self.dm_in_inertia {
                        0.024
                    } else {
                        0.017
                    };
                    if st <= 0.0 {
                        self.x = self.target_x.clamp(self.min_x, self.max_x);
                        self.y = self.target_y.clamp(0.0, self.max_y);
                        self.vx = 0.0;
                        self.vy = 0.0;
                    } else {
                        let (nx, nvx) =
                            critically_damped_spring(self.x, self.target_x, self.vx, st, dt);
                        let (ny, nvy) =
                            critically_damped_spring(self.y, self.target_y, self.vy, st, dt);
                        self.x = nx;
                        self.vx = nvx;
                        self.y = ny;
                        self.vy = nvy;

                        if (self.x - self.target_x).abs() > 0.02
                            || (self.y - self.target_y).abs() > 0.02
                            || self.vx.abs() > 0.5
                            || self.vy.abs() > 0.5
                        {
                            active = true;
                        } else {
                            self.x = self.target_x.clamp(self.min_x, self.max_x);
                            self.y = self.target_y.clamp(0.0, self.max_y);
                            self.vx = 0.0;
                            self.vy = 0.0;
                        }
                    }
                }
                ScrollMode::TouchpadFollow => {
                    // Fallback sub-notch WM_MOUSEWHEEL (Precision mice / non-DM touchpad):
                    // 1. C¹ critically-damped 30ms micro-spring eliminates sawtooth stutter on slow scrolls.
                    // 2. If the user flicked quickly and lifted fingers (packets pause > 48ms),
                    //    seamlessly hand off into silky FreeInertia coasting!
                    if self.tp_coast_armed && self.params.wheel_smooth_s > 0.001 {
                        if let Some(&(last_t, _, _)) = self.tp_samples.back() {
                            if now_s - last_t > 0.048 {
                                self.tp_coast_armed = false;
                                if let Some(&(first_t, _, _)) = self.tp_samples.front() {
                                    let span = (last_t - first_t).max(0.016);
                                    let sum_dx: f64 = self.tp_samples.iter().map(|s| s.1).sum();
                                    let sum_dy: f64 = self.tp_samples.iter().map(|s| s.2).sum();
                                    let est_vx = (sum_dx / span).clamp(-9000.0, 9000.0);
                                    let est_vy = (sum_dy / span).clamp(-9000.0, 9000.0);
                                    if est_vx.hypot(est_vy) > 420.0 {
                                        self.vx = est_vx * 0.92;
                                        self.vy = est_vy * 0.92;
                                        self.mode = ScrollMode::FreeInertia;
                                        self.tp_samples.clear();
                                        active = true;
                                    }
                                }
                            }
                        }
                    }

                    if self.mode == ScrollMode::TouchpadFollow {
                        let st = 0.030;
                        let (nx, nvx) =
                            critically_damped_spring(self.x, self.target_x, self.vx, st, dt);
                        let (ny, nvy) =
                            critically_damped_spring(self.y, self.target_y, self.vy, st, dt);
                        self.x = nx;
                        self.vx = nvx;
                        self.y = ny;
                        self.vy = nvy;

                        if (self.x - self.target_x).abs() > 0.02
                            || (self.y - self.target_y).abs() > 0.02
                            || self.vx.abs() > 0.4
                            || self.vy.abs() > 0.4
                        {
                            active = true;
                        } else {
                            self.x = self.target_x.clamp(self.min_x, self.max_x);
                            self.y = self.target_y.clamp(0.0, self.max_y);
                            self.vx = 0.0;
                            self.vy = 0.0;
                        }
                    }
                }
                ScrollMode::FreeInertia => {
                    // Exact analytic integration of exponential drag v(t) = v0 * e^(-k*t):
                    // dx = v0 * (1 - e^(-k*dt)) / k  (100% framerate-independent!).
                    let k = self.params.pan_friction.max(0.5);
                    let decay = (-k * dt).exp();
                    let factor = (1.0 - decay) / k;
                    self.x += self.vx * factor;
                    self.y += self.vy * factor;
                    self.vx *= decay;
                    self.vy *= decay;

                    if self.x < self.min_x {
                        self.x = self.min_x;
                        self.vx = 0.0;
                    } else if self.x > self.max_x {
                        self.x = self.max_x;
                        self.vx = 0.0;
                    }
                    if self.y < 0.0 {
                        self.y = 0.0;
                        self.vy = 0.0;
                    } else if self.y > self.max_y {
                        self.y = self.max_y;
                        self.vy = 0.0;
                    }
                    self.target_x = self.x;
                    self.target_y = self.y;

                    if self.vx.abs() > 1.5 || self.vy.abs() > 1.5 {
                        active = true;
                    } else {
                        self.vx = 0.0;
                        self.vy = 0.0;
                    }
                }
            }
        }

        // Final hard clamp when overscroll is off
        if !self.params.overscroll_enabled {
            self.x = self.x.clamp(self.min_x, self.max_x);
            self.y = self.y.clamp(0.0, self.max_y);
        } else {
            self.x = self.x.clamp(self.min_x, self.max_x);
            self.y = self.y.clamp(-42.0, self.max_y + 42.0);
        }

        self.animating = active;
        active
    }
}

/// Analytic critically-damped spring (exact closed-form solution, unconditionally stable at any dt).
/// Guarantees C¹ continuity and zero overshoot.
#[inline]
fn critically_damped_spring(
    current: f64,
    target: f64,
    velocity: f64,
    smooth_time: f64,
    dt: f64,
) -> (f64, f64) {
    let omega = 2.0 / smooth_time.max(0.001);
    let x = current - target;
    let exp = (-omega * dt).exp();
    let temp = (velocity + omega * x) * dt;
    let new_vel = (velocity - omega * temp) * exp;
    let new_pos = target + (x + temp) * exp;
    (new_pos, new_vel)
}
