//! The menu-bar / tray panel: a hidden webview created at startup and shown
//! under the tray icon on left click. On macOS it is a non-activating panel
//! that can become key, so it takes the keyboard without bringing YapStack
//! forward. It closes when it loses key (macOS) or focus (Windows), except
//! while the pointer is on the tray icon: that click is the toggle, and
//! closing first would let the same click reopen it.

// `panel_event!` handler signatures must spell out `-> ()`.
#![cfg_attr(target_os = "macos", allow(clippy::unused_unit))]

use std::sync::Mutex;

use serde::Serialize;
use specta::Type;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, Monitor, PhysicalPosition, PhysicalSize, Rect,
    WebviewWindow,
};

use super::audio_level::{set_surface_visible, LevelSurface};
use super::dictation::clipboard_paste;
use super::error::CommandError;
use super::permissions::accessibility_trusted;

pub const WINDOW_TRAY_PANEL: &str = "tray-panel";
pub const OPENED_EVENT: &str = "tray-panel:opened";
pub const CLOSED_EVENT: &str = "tray-panel:closed";

/// Logical points between the panel and the menu bar or taskbar: tight under
/// the macOS menu bar, the Fluent flyout margin on Windows.
#[cfg(target_os = "macos")]
const ANCHOR_GAP: f64 = 6.0;
#[cfg(not(target_os = "macos"))]
const ANCHOR_GAP: f64 = 12.0;

/// The panel's logical width, and the tallest it grows before its list
/// scrolls.
const PANEL_WIDTH: f64 = 320.0;
const PANEL_MAX_HEIGHT: f64 = 560.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }

    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// The screen edge a menu bar or taskbar runs along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// The edge the icon's bar runs along: the side of the work area the icon
/// lies beyond, or, when the bar hides and the work area spans the whole
/// monitor, the edge nearest the icon.
pub fn bar_edge(icon: Bounds, work: Bounds) -> Edge {
    let (cx, cy) = icon.center();
    [
        (cy - work.y, Edge::Top),
        (work.bottom() - cy, Edge::Bottom),
        (cx - work.x, Edge::Left),
        (work.right() - cx, Edge::Right),
    ]
    .into_iter()
    .min_by(|a, b| a.0.total_cmp(&b.0))
    .map_or(Edge::Top, |(_, edge)| edge)
}

/// Where the panel may sit: the work area, less a `bar`-thick band along
/// `edge` of the monitor. An auto-hidden taskbar leaves the work area
/// spanning the whole monitor, so the band is what keeps the panel off the
/// bar once it slides in.
pub fn panel_area(work: Bounds, monitor: Bounds, edge: Edge, bar: f64) -> Bounds {
    let (mut top, mut bottom, mut left, mut right) = (work.y, work.bottom(), work.x, work.right());
    match edge {
        Edge::Top => top = top.max(monitor.y + bar),
        Edge::Bottom => bottom = bottom.min(monitor.bottom() - bar),
        Edge::Left => left = left.max(monitor.x + bar),
        Edge::Right => right = right.min(monitor.right() - bar),
    }
    Bounds {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// Top-left corner for a `width` × `height` panel hung off `icon`: `gap`
/// inside the `area` edge its bar runs along, centred on the icon along that
/// edge, and kept `gap` inside the area's other edges.
pub fn anchor(
    icon: Bounds,
    width: f64,
    height: f64,
    area: Bounds,
    edge: Edge,
    gap: f64,
) -> (f64, f64) {
    let (cx, cy) = icon.center();
    let along_x = (cx - width / 2.0)
        .min(area.right() - gap - width)
        .max(area.x + gap);
    let along_y = (cy - height / 2.0)
        .min(area.bottom() - gap - height)
        .max(area.y + gap);
    match edge {
        Edge::Top => (along_x, area.y + gap),
        Edge::Bottom => (along_x, area.bottom() - gap - height),
        Edge::Left => (area.x + gap, along_y),
        Edge::Right => (area.right() - gap - width, along_y),
    }
}

/// How far the bar holding `icon` reaches in from `edge`, in physical
/// pixels: at least to the icon's far side. That also covers a macOS menu bar
/// set to hide, which leaves the work area spanning the whole screen.
fn bar_thickness(icon: Bounds, monitor: Bounds, edge: Edge) -> f64 {
    let reach = match edge {
        Edge::Top => icon.bottom() - monitor.y,
        Edge::Bottom => monitor.bottom() - icon.y,
        Edge::Left => icon.right() - monitor.x,
        Edge::Right => monitor.right() - icon.x,
    };
    reach.max(taskbar_thickness(icon, edge).unwrap_or(0.0))
}

/// The thickness of the taskbar holding `icon`. The shell reports only the
/// primary taskbar, so an icon outside it gets `None`.
fn taskbar_thickness(icon: Bounds, edge: Edge) -> Option<f64> {
    let bar = primary_taskbar()?;
    let (cx, cy) = icon.center();
    bar.contains(cx, cy).then_some(match edge {
        Edge::Top | Edge::Bottom => bar.height,
        Edge::Left | Edge::Right => bar.width,
    })
}

/// The primary taskbar's rect in physical pixels, from the shell. It keeps
/// its size while an auto-hidden bar is slid away.
#[cfg(target_os = "windows")]
pub fn primary_taskbar() -> Option<Bounds> {
    use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETTASKBARPOS, APPBARDATA};
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    // SAFETY: ABM_GETTASKBARPOS only fills `data`, whose size is in cbSize.
    if unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut data) } == 0 {
        return None;
    }
    Some(Bounds {
        x: data.rc.left.into(),
        y: data.rc.top.into(),
        width: (data.rc.right - data.rc.left).into(),
        height: (data.rc.bottom - data.rc.top).into(),
    })
}

#[cfg(not(target_os = "windows"))]
pub fn primary_taskbar() -> Option<Bounds> {
    None
}

/// The rect containing (`x`, `y`), or the nearest one when the point falls
/// in a gap between rects. `None` without rects.
pub fn containing_or_nearest(rects: &[Bounds], x: f64, y: f64) -> Option<usize> {
    let distance = |b: &Bounds| {
        if b.contains(x, y) {
            return -1.0;
        }
        let dx = (b.x - x).max(x - b.right()).max(0.0);
        let dy = (b.y - y).max(y - b.bottom()).max(0.0);
        dx * dx + dy * dy
    };
    rects
        .iter()
        .enumerate()
        .map(|(i, b)| (distance(b), i))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i)| i)
}

/// The monitor whose physical rect contains the physical point, else the
/// nearest one, else the primary. Tauri's `monitor_from_point` can't be used
/// here: on macOS it tests the point against display bounds in points.
fn monitor_containing_physical_point(app: &AppHandle, x: f64, y: f64) -> Option<Monitor> {
    let monitors = app.available_monitors().unwrap_or_default();
    let rects: Vec<Bounds> = monitors
        .iter()
        .map(|monitor| Bounds {
            x: monitor.position().x.into(),
            y: monitor.position().y.into(),
            width: monitor.size().width.into(),
            height: monitor.size().height.into(),
        })
        .collect();
    match containing_or_nearest(&rects, x, y) {
        Some(i) => monitors.into_iter().nth(i),
        None => app.primary_monitor().ok().flatten(),
    }
}

/// The tray icon's last known bounds, in physical pixels.
#[derive(Default)]
pub struct TrayIconBounds(Mutex<Option<Bounds>>);

fn physical(rect: &Rect) -> Bounds {
    // Tray events report physical rects, so the scale factor is unused.
    let position = rect.position.to_physical::<f64>(1.0);
    let size = rect.size.to_physical::<f64>(1.0);
    Bounds {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    }
}

/// Left click toggles the panel. Right click keeps the native menu, which
/// the tray shows by itself.
pub fn on_tray_event(app: &AppHandle, event: &TrayIconEvent) {
    let rect = match event {
        TrayIconEvent::Click { rect, .. }
        | TrayIconEvent::Enter { rect, .. }
        | TrayIconEvent::Move { rect, .. }
        | TrayIconEvent::Leave { rect, .. } => rect,
        _ => return,
    };
    let icon = physical(rect);
    if let Ok(mut bounds) = app.state::<TrayIconBounds>().0.lock() {
        *bounds = Some(icon);
    }
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        let Some(window) = app.get_webview_window(WINDOW_TRAY_PANEL) else {
            return;
        };
        if window.is_visible().unwrap_or(false) {
            hide(app);
        } else {
            show(app, &window, icon);
        }
    }
}

/// Sizes the panel to `height` logical points (capped) and hangs it off
/// `icon` on the icon's monitor.
fn place(window: &WebviewWindow, icon: Bounds, height: f64) {
    let (cx, cy) = icon.center();
    let Some(monitor) = monitor_containing_physical_point(window.app_handle(), cx, cy) else {
        return;
    };
    let scale = monitor.scale_factor();
    let size = LogicalSize::new(PANEL_WIDTH, height.clamp(1.0, PANEL_MAX_HEIGHT))
        .to_physical::<f64>(scale);
    let rect = |position: PhysicalPosition<i32>, size: PhysicalSize<u32>| Bounds {
        x: position.x.into(),
        y: position.y.into(),
        width: size.width.into(),
        height: size.height.into(),
    };
    let screen = rect(*monitor.position(), *monitor.size());
    let work = monitor.work_area();
    let work = rect(work.position, work.size);
    let edge = bar_edge(icon, work);
    let area = panel_area(work, screen, edge, bar_thickness(icon, screen, edge));
    let (x, y) = anchor(
        icon,
        size.width,
        size.height,
        area,
        edge,
        ANCHOR_GAP * scale,
    );
    let _ = window.set_size(PhysicalSize::new(
        size.width.round() as u32,
        size.height.round() as u32,
    ));
    let _ = window.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
}

fn icon_bounds(app: &AppHandle) -> Option<Bounds> {
    app.state::<TrayIconBounds>().0.lock().ok().and_then(|b| *b)
}

fn show(app: &AppHandle, window: &WebviewWindow, icon: Bounds) {
    if let Ok(size) = window.inner_size() {
        let scale = window.scale_factor().unwrap_or(1.0);
        place(window, icon, f64::from(size.height) / scale);
    }
    // The window's `show` makes the panel key and orders it front without
    // activating the app. The nspanel `show` only orders it front, so the
    // panel would never receive keys. Focusing the webview (not the window,
    // which would activate the app on macOS) routes the keys to the page.
    let _ = window.show();
    #[cfg(target_os = "macos")]
    let _ = AsRef::<tauri::Webview>::as_ref(window).set_focus();
    #[cfg(not(target_os = "macos"))]
    let _ = window.set_focus();
    set_surface_visible(app, LevelSurface::TrayPanel, true);
    let _ = app.emit(OPENED_EVENT, ());
}

fn hide(app: &AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW_TRAY_PANEL) else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
        set_surface_visible(app, LevelSurface::TrayPanel, false);
        let _ = app.emit(CLOSED_EVENT, ());
    }
}

fn dismiss_on_blur(app: &AppHandle) {
    let on_icon = match (icon_bounds(app), app.cursor_position()) {
        (Some(icon), Ok(cursor)) => icon.contains(cursor.x, cursor.y),
        _ => false,
    };
    if !on_icon {
        hide(app);
    }
}

#[cfg(target_os = "macos")]
tauri_nspanel::tauri_panel! {
    panel!(TrayPanel {
        config: {
            can_become_key_window: true,
            can_become_main_window: false,
            is_floating_panel: true
        }
    })

    panel_event!(TrayPanelEvents {
        window_did_resign_key(notification: &NSNotification) -> ()
    })
}

/// Turns the configured `tray-panel` window into the panel and wires its
/// dismissal. Runs once from the setup hook, on the main thread.
pub fn install(app: &AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW_TRAY_PANEL) else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::{CollectionBehavior, PanelLevel, StyleMask, WebviewWindowExt};
        let panel = match window.to_panel::<TrayPanel>() {
            Ok(panel) => panel,
            Err(e) => {
                tracing::error!("failed to convert the tray panel window: {e}");
                return;
            }
        };
        panel.set_level(PanelLevel::PopUpMenu.value());
        if let Err(e) = panel.set_style_mask(StyleMask::empty().nonactivating_panel().into()) {
            tracing::error!("failed to set the tray panel style mask: {e}");
        }
        panel.set_collection_behavior(
            CollectionBehavior::new()
                .can_join_all_spaces()
                .full_screen_auxiliary()
                .transient()
                .into(),
        );
        panel.set_has_shadow(true);
        let handler = TrayPanelEvents::new();
        let app = app.clone();
        handler.window_did_resign_key(move |_| dismiss_on_blur(&app));
        panel.set_event_handler(Some(handler.as_ref()));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let app = app.clone();
        window.on_window_event(move |event| {
            if let tauri::WindowEvent::Focused(false) = event {
                dismiss_on_blur(&app);
            }
        });
    }
}

#[tauri::command]
#[specta::specta]
pub fn hide_tray_panel(app: AppHandle) {
    hide(&app);
}

/// Fits the panel to its content's `height` in logical points, re-hung off
/// the tray icon so a panel rising from a bottom taskbar keeps its bottom edge.
#[tauri::command]
#[specta::specta]
pub fn fit_tray_panel(app: AppHandle, height: f64) {
    if let (Some(window), Some(icon)) =
        (app.get_webview_window(WINDOW_TRAY_PANEL), icon_bounds(&app))
    {
        place(&window, icon, height);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PanelPaste {
    Pasted,
    /// Copied only: macOS won't let YapStack send the paste keystroke until
    /// it is allowed in Accessibility.
    NeedsAccessibility,
}

/// Pastes `text` into the app the user was in before opening the panel. The
/// panel never activates YapStack, so hiding it hands key focus back to that
/// app's window, and the dictation paste then lands there.
#[tauri::command]
#[specta::specta]
pub async fn paste_from_panel(app: AppHandle, text: String) -> Result<PanelPaste, CommandError> {
    if !accessibility_trusted() {
        clipboard_paste(text, false).await?;
        return Ok(PanelPaste::NeedsAccessibility);
    }
    hide(&app);
    if let Err(error) = clipboard_paste(text, true).await {
        reopen(&app);
        return Err(error);
    }
    Ok(PanelPaste::Pasted)
}

/// Shows the panel again under its tray icon, so a failed paste can say so.
fn reopen(app: &AppHandle) {
    let icon = app
        .state::<TrayIconBounds>()
        .0
        .lock()
        .ok()
        .and_then(|bounds| *bounds);
    if let (Some(window), Some(icon)) = (app.get_webview_window(WINDOW_TRAY_PANEL), icon) {
        show(app, &window, icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f64 = 640.0;
    const HEIGHT: f64 = 900.0;

    fn bounds(x: f64, y: f64, width: f64, height: f64) -> Bounds {
        Bounds {
            x,
            y,
            width,
            height,
        }
    }

    /// Everything `place` does short of moving a window.
    fn hang(
        icon: Bounds,
        width: f64,
        height: f64,
        work: Bounds,
        screen: Bounds,
        gap: f64,
    ) -> (f64, f64) {
        let edge = bar_edge(icon, work);
        let area = panel_area(work, screen, edge, bar_thickness(icon, screen, edge));
        anchor(icon, width, height, area, edge, gap)
    }

    #[test]
    fn hangs_under_a_menu_bar_icon() {
        // 2x display, 3024×1964 with a 74 px menu bar.
        let screen = bounds(0.0, 0.0, 3024.0, 1964.0);
        let work = bounds(0.0, 74.0, 3024.0, 1890.0);
        let icon = bounds(2400.0, 0.0, 60.0, 74.0);
        assert_eq!(
            hang(icon, WIDTH, HEIGHT, work, screen, 12.0),
            (2430.0 - WIDTH / 2.0, 86.0)
        );
    }

    #[test]
    fn stays_clear_of_a_hidden_menu_bar() {
        // "Automatically hide the menu bar": the work area is the whole screen.
        let screen = bounds(0.0, 0.0, 3024.0, 1964.0);
        let icon = bounds(2400.0, 0.0, 60.0, 74.0);
        assert_eq!(hang(icon, WIDTH, HEIGHT, screen, screen, 12.0).1, 86.0);
    }

    #[test]
    fn stays_on_screen_for_an_icon_at_the_right_edge() {
        let screen = bounds(0.0, 0.0, 3024.0, 1964.0);
        let work = bounds(0.0, 74.0, 3024.0, 1890.0);
        let icon = bounds(2990.0, 0.0, 34.0, 74.0);
        assert_eq!(
            hang(icon, WIDTH, HEIGHT, work, screen, 12.0).0,
            3024.0 - 12.0 - WIDTH
        );
    }

    #[test]
    fn rises_from_a_bottom_taskbar() {
        // 1920×1080 at 100% with a 48 px taskbar at the bottom.
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let work = bounds(0.0, 0.0, 1920.0, 1032.0);
        let icon = bounds(1700.0, 1040.0, 24.0, 32.0);
        assert_eq!(
            hang(icon, 320.0, 480.0, work, screen, 12.0),
            (1712.0 - 160.0, 1032.0 - 12.0 - 480.0)
        );
    }

    #[test]
    fn sits_beside_a_side_taskbar() {
        // Left taskbar 62 px wide; the icon is near the bottom of it.
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let work = bounds(62.0, 0.0, 1858.0, 1080.0);
        let icon = bounds(19.0, 980.0, 24.0, 24.0);
        assert_eq!(
            hang(icon, 320.0, 480.0, work, screen, 12.0),
            (74.0, 1080.0 - 12.0 - 480.0)
        );

        // Right taskbar, icon near the top: left of the bar, top-aligned.
        let work = bounds(0.0, 0.0, 1858.0, 1080.0);
        let icon = bounds(1877.0, 40.0, 24.0, 24.0);
        assert_eq!(
            hang(icon, 320.0, 480.0, work, screen, 12.0),
            (1858.0 - 12.0 - 320.0, 12.0)
        );
    }

    #[test]
    fn hangs_under_a_top_taskbar() {
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let work = bounds(0.0, 48.0, 1920.0, 1032.0);
        let icon = bounds(1700.0, 8.0, 24.0, 32.0);
        assert_eq!(hang(icon, 320.0, 480.0, work, screen, 12.0), (1552.0, 60.0));
    }

    #[test]
    fn keeps_off_an_auto_hidden_taskbar_on_every_edge() {
        // Auto-hide: the work area is the whole monitor, and the icon sits in
        // the bar that just slid in. The panel must clear the icon's side.
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let cases = [
            (bounds(1700.0, 1040.0, 24.0, 32.0), Edge::Bottom),
            (bounds(1700.0, 8.0, 24.0, 32.0), Edge::Top),
            (bounds(19.0, 980.0, 24.0, 24.0), Edge::Left),
            (bounds(1877.0, 980.0, 24.0, 24.0), Edge::Right),
        ];
        for (icon, edge) in cases {
            assert_eq!(bar_edge(icon, screen), edge);
            let (x, y) = hang(icon, 320.0, 480.0, screen, screen, 12.0);
            let clear = match edge {
                Edge::Bottom => y + 480.0 <= icon.y - 12.0,
                Edge::Top => y >= icon.bottom() + 12.0,
                Edge::Left => x >= icon.right() + 12.0,
                Edge::Right => x + 320.0 <= icon.x - 12.0,
            };
            assert!(clear, "{edge:?}: panel at ({x}, {y}) overlaps the bar");
        }
    }

    #[test]
    fn a_secondary_monitor_uses_its_own_area() {
        // Second display to the left of the main one, with negative x.
        let screen = bounds(-2560.0, 0.0, 2560.0, 1440.0);
        let work = bounds(-2560.0, 50.0, 2560.0, 1390.0);
        let icon = bounds(-1000.0, 0.0, 44.0, 50.0);
        assert_eq!(
            hang(icon, WIDTH, HEIGHT, work, screen, 12.0),
            (-978.0 - WIDTH / 2.0, 62.0)
        );
    }

    #[test]
    fn finds_the_icon_on_a_retina_display_in_physical_pixels() {
        // 1800×1169 pt at 2x; the icon centre is past 1800 in physical pixels.
        let retina = [bounds(0.0, 0.0, 3600.0, 2338.0)];
        assert_eq!(containing_or_nearest(&retina, 3300.0, 24.0), Some(0));
    }

    #[test]
    fn picks_the_display_holding_the_icon_among_several() {
        // A display to the left of the main one, with a negative origin.
        let rects = [
            bounds(0.0, 0.0, 3600.0, 2338.0),
            bounds(-2560.0, -200.0, 2560.0, 1440.0),
        ];
        assert_eq!(containing_or_nearest(&rects, 3300.0, 24.0), Some(0));
        assert_eq!(containing_or_nearest(&rects, -1000.0, -180.0), Some(1));
    }

    #[test]
    fn falls_back_to_the_nearest_display() {
        let rects = [
            bounds(0.0, 0.0, 3600.0, 2338.0),
            bounds(-2560.0, -200.0, 2560.0, 1440.0),
        ];
        // Just past the right edge of the main display.
        assert_eq!(containing_or_nearest(&rects, 3610.0, 10.0), Some(0));
        // Above the left display, outside both.
        assert_eq!(containing_or_nearest(&rects, -1000.0, -260.0), Some(1));
        assert_eq!(containing_or_nearest(&[], 0.0, 0.0), None);
    }

    #[test]
    fn icon_bounds_hit_test() {
        let icon = bounds(10.0, 0.0, 40.0, 24.0);
        assert!(icon.contains(10.0, 0.0));
        assert!(icon.contains(49.9, 23.9));
        assert!(!icon.contains(50.0, 10.0));
        assert!(!icon.contains(30.0, 24.0));
    }
}
