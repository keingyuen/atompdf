//! Native Windows DirectManipulation integration for Precision Touchpad & Touch.
//!
//! Architecture matched to Drawboard PDF (UWP ScrollViewer) and Chromium/Edge:
//! - Registers a real COM `IDirectManipulationViewportEventHandler` on `hwnd` so
//!   touchpad contact and status transitions (`READY -> RUNNING -> INERTIA -> READY`)
//!   ALWAYS wake the Win32 message loop immediately from 0% CPU idle sleep.
//! - Enables `MANUALUPDATE | DISABLEPIXELSNAPPING` so slow, gentle touchpad scrolling
//!   delivers true sub-pixel floats at 120Hz without integer pixel-snapping stutter.
//! - Uses an all-positive `1,000,000 x 1,000,000` virtual content surface centered at
//!   `(500_000, 500_000)` with exact 1:1 `ZoomToRect` reset, giving 500,000px (~300+ screens)
//!   of uninterrupted native Windows inertia runway in every direction with 1/32px f32 precision.
//! - Enables `RAILS_X | RAILS_Y` so vertical reading swipes track cleanly without lateral drift.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use windows::core::{implement, Interface, Result as WinResult};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::DirectManipulation::{
    DirectManipulationManager, IDirectManipulationContent, IDirectManipulationManager,
    IDirectManipulationPrimaryContent, IDirectManipulationUpdateManager,
    IDirectManipulationViewport, IDirectManipulationViewportEventHandler,
    IDirectManipulationViewportEventHandler_Impl, DIRECTMANIPULATION_CONFIGURATION_INTERACTION,
    DIRECTMANIPULATION_CONFIGURATION_RAILS_X, DIRECTMANIPULATION_CONFIGURATION_RAILS_Y,
    DIRECTMANIPULATION_CONFIGURATION_SCALING, DIRECTMANIPULATION_CONFIGURATION_SCALING_INERTIA,
    DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_INERTIA,
    DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X,
    DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y, DIRECTMANIPULATION_DISABLED,
    DIRECTMANIPULATION_INERTIA, DIRECTMANIPULATION_INPUT_MODE_AUTOMATIC,
    DIRECTMANIPULATION_INPUT_MODE_MANUAL, DIRECTMANIPULATION_READY, DIRECTMANIPULATION_RUNNING,
    DIRECTMANIPULATION_STATUS, DIRECTMANIPULATION_SUSPENDED,
    DIRECTMANIPULATION_VIEWPORT_OPTIONS_DISABLEPIXELSNAPPING,
    DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the main HWND whenever DirectManipulation changes viewport status,
/// guaranteeing instant wake-up from `WaitMessage()` idle sleep.
pub const WM_APP_DM_WAKEUP: u32 = WM_APP + 2;

/// All-positive virtual content surface (DirectManipulation rejects/clamps negative rects).
/// Center at 500,000 gives 500,000 physical pixels (~300 screens) of inertia runway in all
/// 4 directions while keeping `f32` mantissa precision at 0.03125px (1/32 physical pixel!).
const CONTENT_SIZE_PX: i32 = 1_000_000;
const CONTENT_ORIGIN_PX: f32 = 500_000.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct DirectManipDelta {
    pub dx_px: f64,
    pub dy_px: f64,
    pub scale_ratio: f64,
    pub active: bool,
    pub in_inertia: bool,
}

struct DmSharedState {
    hwnd_raw: isize,
    status: AtomicI32,
    content_dirty: AtomicBool,
    resetting: AtomicBool,
}

impl DmSharedState {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd_raw: hwnd.0 as isize,
            status: AtomicI32::new(DIRECTMANIPULATION_READY.0),
            content_dirty: AtomicBool::new(false),
            resetting: AtomicBool::new(false),
        }
    }

    fn is_status_active(&self) -> bool {
        let s = DIRECTMANIPULATION_STATUS(self.status.load(Ordering::Relaxed));
        s == DIRECTMANIPULATION_RUNNING || s == DIRECTMANIPULATION_INERTIA
    }

    fn post_wakeup(&self, current: i32, previous: i32) {
        unsafe {
            let hwnd = HWND(self.hwnd_raw as *mut c_void);
            let _ = PostMessageW(
                hwnd,
                WM_APP_DM_WAKEUP,
                WPARAM(current as usize),
                LPARAM(previous as isize),
            );
        }
    }
}

#[implement(IDirectManipulationViewportEventHandler)]
struct ViewportEventHandler {
    shared: Arc<DmSharedState>,
}

impl IDirectManipulationViewportEventHandler_Impl for ViewportEventHandler_Impl {
    fn OnViewportStatusChanged(
        &self,
        _viewport: Option<&IDirectManipulationViewport>,
        current: DIRECTMANIPULATION_STATUS,
        previous: DIRECTMANIPULATION_STATUS,
    ) -> WinResult<()> {
        self.shared.status.store(current.0, Ordering::Relaxed);
        if !self.shared.resetting.load(Ordering::Relaxed) {
            self.shared.content_dirty.store(true, Ordering::Relaxed);
            self.shared.post_wakeup(current.0, previous.0);
        }
        Ok(())
    }

    fn OnViewportUpdated(&self, _viewport: Option<&IDirectManipulationViewport>) -> WinResult<()> {
        if !self.shared.resetting.load(Ordering::Relaxed) {
            self.shared.content_dirty.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    fn OnContentUpdated(
        &self,
        _viewport: Option<&IDirectManipulationViewport>,
        _content: Option<&IDirectManipulationContent>,
    ) -> WinResult<()> {
        if !self.shared.resetting.load(Ordering::Relaxed) {
            self.shared.content_dirty.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}

pub struct DirectManipController {
    manager: IDirectManipulationManager,
    update_manager: IDirectManipulationUpdateManager,
    viewport: IDirectManipulationViewport,
    content: IDirectManipulationContent,
    _event_handler: IDirectManipulationViewportEventHandler,
    event_cookie: u32,
    shared: Arc<DmSharedState>,

    width_px: i32,
    height_px: i32,
    last_scale: f32,
    last_tx: f32,
    last_ty: f32,
    was_active: bool,
    in_inertia: bool,
    /// Keeps the 120Hz poll loop awake right after `DM_POINTERHITTEST` while
    /// DirectManipulation transitions from `READY` -> `RUNNING`.
    contact_until_s: f64,
}

impl DirectManipController {
    pub fn try_new(hwnd: HWND, width_px: i32, height_px: i32) -> Option<Self> {
        let w = width_px.max(1);
        let h = height_px.max(1);
        unsafe {
            let manager: IDirectManipulationManager =
                CoCreateInstance(&DirectManipulationManager, None, CLSCTX_INPROC_SERVER).ok()?;
            let update_manager = manager.GetUpdateManager().ok()?;
            let viewport: IDirectManipulationViewport =
                manager.CreateViewport(None, hwnd).ok()?;

            // MANUALUPDATE: app calls `Update(None)` in its 120Hz VSync loop.
            // DISABLEPIXELSNAPPING: critical for silky slow/gentle touchpad scrolling!
            let opts = DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE
                | DIRECTMANIPULATION_VIEWPORT_OPTIONS_DISABLEPIXELSNAPPING;
            if viewport.SetViewportOptions(opts).is_err() {
                let _ = viewport.SetViewportOptions(DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE);
            }

            let config = DIRECTMANIPULATION_CONFIGURATION_INTERACTION
                | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X
                | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y
                | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_INERTIA
                | DIRECTMANIPULATION_CONFIGURATION_RAILS_X
                | DIRECTMANIPULATION_CONFIGURATION_RAILS_Y
                | DIRECTMANIPULATION_CONFIGURATION_SCALING
                | DIRECTMANIPULATION_CONFIGURATION_SCALING_INERTIA;
            viewport.ActivateConfiguration(config).ok()?;

            let _ = viewport.SetInputMode(DIRECTMANIPULATION_INPUT_MODE_AUTOMATIC);
            let _ = viewport.SetUpdateMode(DIRECTMANIPULATION_INPUT_MODE_MANUAL);

            let rect = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            viewport.SetViewportRect(&rect).ok()?;

            let content: IDirectManipulationContent = viewport.GetPrimaryContent().ok()?;
            let content_rect = RECT {
                left: 0,
                top: 0,
                right: CONTENT_SIZE_PX,
                bottom: CONTENT_SIZE_PX,
            };
            let _ = content.SetContentRect(&content_rect);

            // Wide zoom boundaries so touchpad pinch-to-zoom never hits premature DM walls.
            if let Ok(primary) = content.cast::<IDirectManipulationPrimaryContent>() {
                let _ = primary.SetZoomBoundaries(0.1, 10.0);
            }

            let shared = Arc::new(DmSharedState::new(hwnd));
            let event_handler: IDirectManipulationViewportEventHandler = ViewportEventHandler {
                shared: Arc::clone(&shared),
            }
            .into();
            let event_cookie = viewport.AddEventHandler(hwnd, &event_handler).ok()?;

            manager.Activate(hwnd).ok()?;
            viewport.Enable().ok()?;

            let mut ctrl = Self {
                manager,
                update_manager,
                viewport,
                content,
                _event_handler: event_handler,
                event_cookie,
                shared,
                width_px: w,
                height_px: h,
                last_scale: 1.0,
                last_tx: -CONTENT_ORIGIN_PX,
                last_ty: -CONTENT_ORIGIN_PX,
                was_active: false,
                in_inertia: false,
                contact_until_s: -1.0,
            };
            ctrl.reset_virtual_transform();
            Some(ctrl)
        }
    }

    fn reset_virtual_transform(&mut self) {
        self.shared.resetting.store(true, Ordering::Relaxed);
        let w = self.width_px.max(1) as f32;
        let h = self.height_px.max(1) as f32;
        unsafe {
            // Exact 1:1 scale centered at (500_000, 500_000) in the 1,000,000x1,000,000 surface.
            let _ = self.viewport.ZoomToRect(
                CONTENT_ORIGIN_PX,
                CONTENT_ORIGIN_PX,
                CONTENT_ORIGIN_PX + w,
                CONTENT_ORIGIN_PX + h,
                false,
            );
            let _ = self.update_manager.Update(None);
            let mut m = [1.0f32, 0.0, 0.0, 1.0, -CONTENT_ORIGIN_PX, -CONTENT_ORIGIN_PX];
            if self.content.GetContentTransform(&mut m).is_ok() {
                self.last_scale = m[0].max(0.05);
                self.last_tx = m[4];
                self.last_ty = m[5];
            } else {
                self.last_scale = 1.0;
                self.last_tx = -CONTENT_ORIGIN_PX;
                self.last_ty = -CONTENT_ORIGIN_PX;
            }
        }
        self.shared.content_dirty.store(false, Ordering::Relaxed);
        self.shared.resetting.store(false, Ordering::Relaxed);
    }

    pub fn resize(&mut self, width_px: i32, height_px: i32) {
        self.width_px = width_px.max(1);
        self.height_px = height_px.max(1);
        let rect = RECT {
            left: 0,
            top: 0,
            right: self.width_px,
            bottom: self.height_px,
        };
        unsafe {
            let _ = self.viewport.SetViewportRect(&rect);
        }
        if !self.was_active {
            self.reset_virtual_transform();
        }
    }

    /// Re-verifies that DirectManipulation is active & enabled (e.g., after window focus/resume).
    pub fn ensure_active(&mut self, hwnd: HWND) {
        unsafe {
            let status = self
                .viewport
                .GetStatus()
                .unwrap_or(DIRECTMANIPULATION_DISABLED);
            if status == DIRECTMANIPULATION_DISABLED || status == DIRECTMANIPULATION_SUSPENDED {
                let _ = self.manager.Activate(hwnd);
                let _ = self.viewport.Enable();
                if !self.was_active {
                    self.reset_virtual_transform();
                }
            }
        }
    }

    /// Called on `DM_POINTERHITTEST` (0x0250) to hand off Precision Touchpad / Touch contact.
    /// Keeps the 120Hz loop awake for 850ms so `READY -> RUNNING` transition is NEVER missed!
    pub fn on_pointer_hit_test(&mut self, hwnd: HWND, pointer_id: u32, now_s: f64) -> bool {
        self.ensure_active(hwnd);
        let ok = unsafe { self.viewport.SetContact(pointer_id).is_ok() };
        if ok {
            self.contact_until_s = now_s + 0.85;
            self.shared.content_dirty.store(true, Ordering::Relaxed);
        }
        ok
    }

    /// Called when `WM_APP_DM_WAKEUP` is dispatched so the loop keeps polling immediately.
    pub fn on_wakeup_message(&mut self, now_s: f64) {
        if self.shared.is_status_active() {
            self.contact_until_s = self.contact_until_s.max(now_s + 0.5);
        }
    }

    /// Polls DirectManipulation on every 120Hz VSync frame and returns incremental pixel/scale deltas.
    /// `anchor_x_px`, `anchor_y_px` are the cursor position in client physical pixels for pinch zoom.
    pub fn poll_frame(
        &mut self,
        now_s: f64,
        anchor_x_px: f64,
        anchor_y_px: f64,
    ) -> DirectManipDelta {
        unsafe {
            let _ = self.update_manager.Update(None);
            let status = self
                .viewport
                .GetStatus()
                .unwrap_or(DIRECTMANIPULATION_READY);
            self.shared.status.store(status.0, Ordering::Relaxed);
            self.shared.content_dirty.store(false, Ordering::Relaxed);

            let is_running = status == DIRECTMANIPULATION_RUNNING;
            let is_inertia = status == DIRECTMANIPULATION_INERTIA;
            let is_active = is_running || is_inertia;

            if is_active {
                let mut m = [1.0f32, 0.0, 0.0, 1.0, self.last_tx, self.last_ty];
                if self.content.GetContentTransform(&mut m).is_ok() {
                    let scale = m[0].max(0.05);
                    let tx = m[4];
                    let ty = m[5];

                    let ratio = (scale / self.last_scale.max(0.05)) as f64;
                    // Subtract pure anchor zoom shift so pinch-zoom never induces pan drift.
                    let tx_pure = anchor_x_px - (anchor_x_px - self.last_tx as f64) * ratio;
                    let ty_pure = anchor_y_px - (anchor_y_px - self.last_ty as f64) * ratio;
                    let mut dx_px = tx as f64 - tx_pure;
                    let mut dy_px = ty as f64 - ty_pure;

                    // Sanity guard against any huge OS coordinate resync spike
                    if dx_px.abs() > 25_000.0 || dy_px.abs() > 25_000.0 {
                        dx_px = 0.0;
                        dy_px = 0.0;
                    }

                    self.last_scale = scale;
                    self.last_tx = tx;
                    self.last_ty = ty;
                    self.was_active = true;
                    self.in_inertia = is_inertia;
                    self.contact_until_s = self.contact_until_s.max(now_s + 0.12);

                    return DirectManipDelta {
                        dx_px,
                        dy_px,
                        scale_ratio: if (ratio - 1.0).abs() < 1e-6 { 1.0 } else { ratio },
                        active: true,
                        in_inertia: is_inertia,
                    };
                }
            } else if self.was_active {
                // Gesture + inertia finished cleanly -> re-center virtual surface at exact 1:1!
                self.was_active = false;
                self.in_inertia = false;
                self.reset_virtual_transform();
            }
        }

        DirectManipDelta::default()
    }

    /// True if DirectManipulation is manipulating, coasting in inertia, or awaiting
    /// initial finger motion right after `DM_POINTERHITTEST`.
    pub fn needs_polling(&self, now_s: f64) -> bool {
        self.was_active
            || self.in_inertia
            || now_s < self.contact_until_s
            || self.shared.is_status_active()
            || self.shared.content_dirty.load(Ordering::Relaxed)
    }

    pub fn is_active(&self) -> bool {
        self.was_active || self.in_inertia
    }

    #[cfg(test)]
    pub fn current_transform(&self) -> Option<[f32; 6]> {
        let mut m = [0.0f32; 6];
        unsafe { self.content.GetContentTransform(&mut m).ok().map(|_| m) }
    }

    pub fn deactivate(&self, hwnd: HWND) {
        unsafe {
            let _ = self.viewport.RemoveEventHandler(self.event_cookie);
            let _ = self.viewport.Abandon();
            let _ = self.manager.Deactivate(hwnd);
        }
    }
}
