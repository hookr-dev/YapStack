//! The ambient surface: one small always-on-top window that speaks only while
//! something is live or just happened. On a notched Mac it is a true-black
//! extension of the notch; elsewhere it is a dark pill under the menu bar or
//! above the taskbar.
//!
//! The page owns the shape and its springs. Rust only places the window: the
//! page asks for a size with [`fit_ambient`], and Rust anchors that size to
//! the primary display's notch, menu bar or taskbar. The display is read on
//! every fit, so a changed display is picked up on the next one.
//!
//! On macOS the window is larger than the shape it draws, so it lets the
//! pointer through by default. The page reports the shape's rect with each
//! fit; a mouse-moved monitor hit-tests the pointer against it, takes clicks
//! only inside it, and reports hover with a little hysteresis.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;
#[cfg(target_os = "macos")]
use tauri::{Emitter, Manager};

use super::audio_level::{set_surface_visible, LevelSurface};
use super::error::CommandError;
use super::tray_panel::Bounds;
#[cfg(any(not(target_os = "macos"), test))]
use super::tray_panel::{bar_edge, panel_area, Edge};

pub const WINDOW_AMBIENT: &str = "ambient";
/// Rust → page: the pointer entered (`true`) or left (`false`) the shape.
#[cfg(target_os = "macos")]
pub const HOVER_EVENT: &str = "ambient:hover";

/// How far the shape overlaps the bezel on each side of the hardware notch,
/// so no seam shows between them.
#[cfg(any(target_os = "macos", test))]
const NOTCH_OVERLAP: f64 = 2.0;

/// Which edge of the window is pinned: the top edge hangs down from the
/// screen top or the menu bar; the bottom edge rests on a bottom taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AmbientAnchor {
    Top,
    // macOS hangs every surface from the top.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Bottom,
}

/// What the primary display offers the ambient surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AmbientDisplay {
    /// A notched screen. The size is the black shape that covers the
    /// hardware notch, bezel overlap included, in points.
    // Only macOS has notched displays.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Notch { width: f64, height: f64 },
    /// No notch: a floating pill hung off the menu bar or the taskbar.
    Pill { anchor: AmbientAnchor },
}

/// A rect in the window's own top-left space, in logical points.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Type)]
pub struct WindowRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl From<WindowRect> for Bounds {
    fn from(r: WindowRect) -> Self {
        Bounds {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }
    }
}

/// How far the pointer may stray past the shape before a hover ends, so a
/// pointer resting on its edge doesn't flap.
#[cfg(any(target_os = "macos", test))]
const HOVER_SLACK: f64 = 4.0;

/// Where the pointer stands against the shape: `over` is the hover the page
/// sees, `inside` decides whether the window takes clicks.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PointerHit {
    pub over: bool,
    pub inside: bool,
}

/// Hit-tests a window-local point against the shape's rect. Hover starts
/// inside the rect and ends only past it plus [`HOVER_SLACK`]; clicks are
/// taken only strictly inside it. No rect (a hidden window) hits nothing.
#[cfg(any(target_os = "macos", test))]
pub fn hit_test(was_over: bool, rect: Option<Bounds>, x: f64, y: f64) -> PointerHit {
    let Some(rect) = rect else {
        return PointerHit::default();
    };
    let inside = rect.contains(x, y);
    let slack = Bounds {
        x: rect.x - HOVER_SLACK,
        y: rect.y - HOVER_SLACK,
        width: rect.width + 2.0 * HOVER_SLACK,
        height: rect.height + 2.0 * HOVER_SLACK,
    };
    PointerHit {
        over: inside || (was_over && slack.contains(x, y)),
        inside,
    }
}

/// The shape's rect from the last fit and where the pointer stood against
/// it at the last reconcile.
#[cfg(target_os = "macos")]
#[derive(Default)]
struct Pointer {
    rect: Option<Bounds>,
    hit: PointerHit,
}

#[cfg(target_os = "macos")]
#[derive(Default)]
pub struct AmbientPointer(std::sync::Mutex<Pointer>);

/// A point the window hangs from: centred on `x`, with its `edge` on `y`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub x: f64,
    pub y: f64,
    pub edge: AmbientAnchor,
}

/// The window's rect for a `width` × `height` envelope hung from `anchor`.
pub fn frame_at(anchor: Anchor, width: f64, height: f64) -> Bounds {
    let y = match anchor.edge {
        AmbientAnchor::Top => anchor.y,
        AmbientAnchor::Bottom => anchor.y - height,
    };
    Bounds {
        x: anchor.x - width / 2.0,
        y,
        width,
        height,
    }
}

/// The shape that covers a screen's notch, in the screen's top-left space:
/// the gap between the two menu-bar areas beside the camera, `inset` tall,
/// widened by the bezel overlap. `None` for a screen without a notch.
#[cfg(any(target_os = "macos", test))]
pub fn notch_rect(screen: Bounds, left: f64, right: f64, inset: f64) -> Option<Bounds> {
    let width = screen.width - left - right;
    (inset > 0.0 && width > 0.0).then_some(Bounds {
        x: screen.x + left - NOTCH_OVERLAP,
        y: screen.y,
        width: width + 2.0 * NOTCH_OVERLAP,
        height: inset,
    })
}

/// Where the pill rests on a display with a taskbar: centred along the work
/// area, on the taskbar's side for a top bar, at the bottom otherwise. Side
/// taskbars leave the pill at the bottom, where it reads as part of the
/// screen rather than of the bar. Without the shell's rect it assumes a
/// bottom bar, and an auto-hidden bar's band is kept clear as in the panel.
#[cfg(any(not(target_os = "macos"), test))]
pub fn taskbar_anchor(work: Bounds, monitor: Bounds, taskbar: Option<Bounds>) -> Anchor {
    let (edge, thickness) = match taskbar {
        Some(bar) => {
            let edge = bar_edge(bar, work);
            let thickness = match edge {
                Edge::Top | Edge::Bottom => bar.height,
                Edge::Left | Edge::Right => bar.width,
            };
            (edge, thickness)
        }
        None => (Edge::Bottom, 0.0),
    };
    let area = panel_area(work, monitor, edge, thickness);
    let (x, _) = area.center();
    if edge == Edge::Top {
        Anchor {
            x,
            y: area.y,
            edge: AmbientAnchor::Top,
        }
    } else {
        Anchor {
            x,
            y: area.bottom(),
            edge: AmbientAnchor::Bottom,
        }
    }
}

#[cfg(target_os = "macos")]
tauri_nspanel::tauri_panel! {
    panel!(AmbientPanel {
        config: {
            can_become_key_window: false,
            can_become_main_window: false,
            is_floating_panel: true
        }
    })
}

/// Turns the configured `ambient` window into a non-activating panel above
/// the menu bar that follows every Space and lets the pointer through, and
/// starts the pointer monitors that drive [`reconcile_pointer`]. The panel
/// never becomes key, so WebKit's own hover tracking can't be trusted in
/// it. Runs once from the setup hook, on the main thread.
pub fn install(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        use block2::RcBlock;
        use std::ptr::NonNull;
        use tauri_nspanel::objc2_app_kit::{NSEvent, NSEventMask};
        use tauri_nspanel::{CollectionBehavior, PanelLevel, StyleMask, WebviewWindowExt};
        app.manage(AmbientPointer::default());
        let Some(window) = app.get_webview_window(WINDOW_AMBIENT) else {
            return;
        };
        let panel = match window.to_panel::<AmbientPanel>() {
            Ok(panel) => panel,
            Err(e) => {
                tracing::error!("failed to convert the ambient window: {e}");
                return;
            }
        };
        panel.set_level(PanelLevel::MainMenu.value() + 3);
        if let Err(e) = panel.set_style_mask(StyleMask::empty().nonactivating_panel().into()) {
            tracing::error!("failed to set the ambient panel style mask: {e}");
        }
        panel.set_collection_behavior(
            CollectionBehavior::new()
                .can_join_all_spaces()
                .full_screen_auxiliary()
                .stationary()
                .ignores_cycle()
                .into(),
        );
        panel.set_has_shadow(false);
        panel.set_ignores_mouse_events(true);
        panel.set_accepts_mouse_moved_events(true);

        // Moves over other apps reach the global monitor; moves over this
        // app's windows, the panel included, reach the local one.
        let mask = NSEventMask::MouseMoved;
        let global = app.clone();
        let global = RcBlock::new(move |_: NonNull<NSEvent>| reconcile_pointer(&global));
        let local = app.clone();
        let local = RcBlock::new(move |event: NonNull<NSEvent>| {
            reconcile_pointer(&local);
            event.as_ptr()
        });
        let global = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global);
        // SAFETY: the handler returns the event it was given, unchanged.
        let local = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) };
        if global.is_none() || local.is_none() {
            tracing::error!("failed to watch the pointer for the ambient surface");
        }
        // The monitors live as long as the app.
        std::mem::forget((global, local));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// Hit-tests the pointer against the shape's rect, lets the panel take
/// clicks only inside it, and tells the page when hover changes. Runs on
/// every pointer move and after every fit, so a shape that grows or shrinks
/// under a still pointer is picked up too. Main thread only.
#[cfg(target_os = "macos")]
pub fn reconcile_pointer(app: &AppHandle) {
    use tauri_nspanel::objc2_app_kit::NSEvent;
    use tauri_nspanel::ManagerExt;
    let Some(state) = app.try_state::<AmbientPointer>() else {
        return;
    };
    let Ok(panel) = app.get_webview_panel(WINDOW_AMBIENT) else {
        return;
    };
    let mut pointer = state
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let window = panel.as_panel();
    let rect = if panel.is_visible() {
        pointer.rect
    } else {
        None
    };
    let frame = window.frame();
    let mouse = NSEvent::mouseLocation();
    let x = mouse.x - frame.origin.x;
    let y = frame.origin.y + frame.size.height - mouse.y;
    let hit = hit_test(pointer.hit.over, rect, x, y);
    let was = std::mem::replace(&mut pointer.hit, hit);
    drop(pointer);
    if hit.inside != was.inside {
        window.setIgnoresMouseEvents(!hit.inside);
    }
    if hit.over != was.over {
        let _ = app.emit_to(WINDOW_AMBIENT, HOVER_EVENT, hit.over);
    }
}

/// The primary (menu-bar) screen's display kind and anchor, in its top-left
/// space, plus its height for flipping into AppKit's bottom-left space.
#[cfg(target_os = "macos")]
fn primary_screen(
    mtm: tauri_nspanel::objc2_foundation::MainThreadMarker,
) -> Option<(AmbientDisplay, Anchor, f64)> {
    use tauri_nspanel::objc2_app_kit::{NSScreen, NSStatusBar};
    let screen = NSScreen::screens(mtm).firstObject()?;
    let frame = screen.frame();
    let bounds = Bounds {
        x: 0.0,
        y: 0.0,
        width: frame.size.width,
        height: frame.size.height,
    };
    let notch = notch_rect(
        bounds,
        screen.auxiliaryTopLeftArea().size.width,
        screen.auxiliaryTopRightArea().size.width,
        screen.safeAreaInsets().top,
    );
    let (display, anchor) = match notch {
        Some(notch) => (
            AmbientDisplay::Notch {
                width: notch.width,
                height: notch.height,
            },
            Anchor {
                x: notch.center().0,
                y: 0.0,
                edge: AmbientAnchor::Top,
            },
        ),
        None => {
            let visible = screen.visibleFrame();
            let bar = frame.origin.y + frame.size.height - (visible.origin.y + visible.size.height);
            // A menu bar set to hide leaves no gap, so hang under where it
            // shows when it slides in.
            let bar = if bar > 0.0 {
                bar
            } else {
                NSStatusBar::systemStatusBar().thickness()
            };
            (
                AmbientDisplay::Pill {
                    anchor: AmbientAnchor::Top,
                },
                Anchor {
                    x: bounds.width / 2.0,
                    y: bar,
                    edge: AmbientAnchor::Top,
                },
            )
        }
    };
    Some((display, anchor, frame.size.height))
}

#[cfg(target_os = "macos")]
fn fit_panel(
    app: &AppHandle,
    width: f64,
    height: f64,
    hit: Option<WindowRect>,
) -> Option<AmbientDisplay> {
    use tauri_nspanel::objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
    use tauri_nspanel::ManagerExt;
    let mtm = MainThreadMarker::new()?;
    let panel = app.get_webview_panel(WINDOW_AMBIENT).ok()?;
    let (display, anchor, screen_height) = primary_screen(mtm)?;
    let shown = width > 0.0 && height > 0.0;
    if let Some(state) = app.try_state::<AmbientPointer>() {
        let mut pointer = state
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pointer.rect = hit.filter(|_| shown).map(Bounds::from);
    }
    if !shown {
        panel.hide();
        reconcile_pointer(app);
        return Some(display);
    }
    let frame = frame_at(anchor, width, height);
    let rect = NSRect::new(
        NSPoint::new(frame.x, screen_height - frame.y - frame.height),
        NSSize::new(frame.width, frame.height),
    );
    // One atomic frame change, so the window never shows a moved-but-not-
    // resized state, and none at all when nothing moved: WebKit shows a
    // stale layer for a frame after every resize.
    let window = panel.as_panel();
    if window.frame() != rect {
        window.setFrame_display(rect, true);
    }
    panel.show();
    reconcile_pointer(app);
    Some(display)
}

#[cfg(not(target_os = "macos"))]
fn fit_window(app: &AppHandle, width: f64, height: f64) -> Result<AmbientDisplay, CommandError> {
    use super::tray_panel::primary_taskbar;
    use tauri::{Manager, PhysicalPosition, PhysicalSize};
    let internal = |message: String| CommandError::Internal { message };
    let window = app
        .get_webview_window(WINDOW_AMBIENT)
        .ok_or_else(|| internal("no ambient window".into()))?;
    let monitor = window
        .primary_monitor()
        .map_err(|e| internal(e.to_string()))?
        .ok_or_else(|| internal("no primary monitor".into()))?;
    let rect = |position: PhysicalPosition<i32>, size: PhysicalSize<u32>| Bounds {
        x: position.x.into(),
        y: position.y.into(),
        width: size.width.into(),
        height: size.height.into(),
    };
    let screen = rect(*monitor.position(), *monitor.size());
    let work = monitor.work_area();
    let work = rect(work.position, work.size);
    let taskbar = primary_taskbar().filter(|bar| {
        let (x, y) = bar.center();
        screen.contains(x, y)
    });
    let anchor = taskbar_anchor(work, screen, taskbar);
    let display = AmbientDisplay::Pill {
        anchor: anchor.edge,
    };
    if width <= 0.0 || height <= 0.0 {
        let _ = window.hide();
        return Ok(display);
    }
    let scale = monitor.scale_factor();
    let frame = frame_at(anchor, width * scale, height * scale);
    let _ = window.set_size(PhysicalSize::new(
        frame.width.round() as u32,
        frame.height.round() as u32,
    ));
    let _ = window.set_position(PhysicalPosition::new(
        frame.x.round() as i32,
        frame.y.round() as i32,
    ));
    let _ = window.set_always_on_top(true);
    let _ = window.show();
    Ok(display)
}

/// Places the ambient window as a `width` × `height` envelope in logical
/// points, hung from the primary display's notch, menu bar or taskbar, and
/// shows it. An empty envelope hides it. `levels` says whether the fitted
/// face draws the live level, which streams only while it does. `hit` is
/// the rect the page draws in, in the window's top-left space: on macOS the
/// window takes clicks and reports hover only there; elsewhere the page
/// tracks hover itself. Returns the display as read for this fit.
#[tauri::command]
#[specta::specta]
pub async fn fit_ambient(
    app: AppHandle,
    width: f64,
    height: f64,
    levels: bool,
    hit: Option<WindowRect>,
) -> Result<AmbientDisplay, CommandError> {
    let shown = width > 0.0 && height > 0.0;
    set_surface_visible(&app, LevelSurface::Ambient, shown && levels);
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let _ = tx.send(fit_panel(&handle, width, height, hit));
        })
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })?;
        rx.await
            .ok()
            .flatten()
            .ok_or_else(|| CommandError::Internal {
                message: "the ambient panel or the primary screen is missing".into(),
            })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = hit;
        fit_window(&app, width, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f64, y: f64, width: f64, height: f64) -> Bounds {
        Bounds {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn hovers_from_the_shape_and_leaves_only_past_its_slack() {
        // The 224 × 38 notch centred in a 524-wide window.
        let rest = Some(bounds(150.0, 0.0, 224.0, 38.0));
        let lifted = Some(bounds(100.0, 0.0, 324.0, 42.0));
        // Beside the notch, over the menu bar: no hover, clicks pass.
        assert_eq!(hit_test(false, rest, 140.0, 10.0), PointerHit::default());
        // Entering the bare notch hovers and takes clicks.
        let hit = hit_test(false, rest, 160.0, 10.0);
        assert_eq!(
            hit,
            PointerHit {
                over: true,
                inside: true
            }
        );
        // Lifted, a pointer just past the edge stays over but lets clicks
        // through; past the slack it leaves.
        let edge = hit_test(true, lifted, 98.0, 44.0);
        assert_eq!(
            edge,
            PointerHit {
                over: true,
                inside: false
            }
        );
        assert!(!hit_test(true, lifted, 95.0, 10.0).over);
        assert!(!hit_test(true, lifted, 200.0, 47.0).over);
        // Not yet over, the slack doesn't count.
        assert!(!hit_test(false, lifted, 98.0, 10.0).over);
    }

    #[test]
    fn a_shape_shrinking_under_a_still_pointer_ends_the_hover() {
        let lifted = Some(bounds(100.0, 0.0, 324.0, 42.0));
        let rest = Some(bounds(150.0, 0.0, 224.0, 38.0));
        let hit = hit_test(false, lifted, 120.0, 30.0);
        assert!(hit.over);
        assert_eq!(hit_test(hit.over, rest, 120.0, 30.0), PointerHit::default());
    }

    #[test]
    fn a_hidden_window_hits_nothing() {
        assert_eq!(hit_test(true, None, 10.0, 10.0), PointerHit::default());
    }

    #[test]
    fn covers_the_notch_between_the_menu_bar_areas() {
        // 14" MacBook Pro at its default scaled size: 1512 pt wide, with
        // 662.5 pt of menu bar each side of a 187 pt camera housing.
        let screen = bounds(0.0, 0.0, 1512.0, 982.0);
        let notch = notch_rect(screen, 662.5, 662.5, 32.0).unwrap();
        assert_eq!(notch, bounds(660.5, 0.0, 191.0, 32.0));
        assert_eq!(notch.center().0, 756.0);
    }

    #[test]
    fn an_off_centre_notch_keeps_its_own_centre() {
        let screen = bounds(0.0, 0.0, 1728.0, 1117.0);
        let notch = notch_rect(screen, 760.0, 780.0, 38.0).unwrap();
        assert_eq!(notch.x, 758.0);
        assert_eq!(notch.width, 192.0);
        assert_eq!(notch.center().0, 854.0);
    }

    #[test]
    fn a_screen_without_a_notch_has_no_notch_rect() {
        let screen = bounds(0.0, 0.0, 2560.0, 1440.0);
        assert_eq!(notch_rect(screen, 0.0, 0.0, 0.0), None);
        // Aux areas spanning the whole bar leave no camera gap.
        assert_eq!(notch_rect(screen, 1280.0, 1280.0, 32.0), None);
    }

    #[test]
    fn the_resting_notch_frame_is_exactly_the_notch() {
        let screen = bounds(0.0, 0.0, 1512.0, 982.0);
        let notch = notch_rect(screen, 662.5, 662.5, 32.0).unwrap();
        let anchor = Anchor {
            x: notch.center().0,
            y: 0.0,
            edge: AmbientAnchor::Top,
        };
        assert_eq!(frame_at(anchor, notch.width, notch.height), notch);
        // Wider envelopes stay centred on the camera and pinned to the top.
        assert_eq!(
            frame_at(anchor, 460.0, 200.0),
            bounds(526.0, 0.0, 460.0, 200.0)
        );
    }

    #[test]
    fn a_menu_bar_pill_hangs_under_the_bar() {
        let anchor = Anchor {
            x: 1280.0,
            y: 25.0,
            edge: AmbientAnchor::Top,
        };
        assert_eq!(
            frame_at(anchor, 200.0, 62.0),
            bounds(1180.0, 25.0, 200.0, 62.0)
        );
    }

    #[test]
    fn rests_above_a_bottom_taskbar() {
        // 1920×1080 at 100% with a 48 px taskbar.
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let work = bounds(0.0, 0.0, 1920.0, 1032.0);
        let bar = bounds(0.0, 1032.0, 1920.0, 48.0);
        let anchor = taskbar_anchor(work, screen, Some(bar));
        assert_eq!(anchor.edge, AmbientAnchor::Bottom);
        assert_eq!((anchor.x, anchor.y), (960.0, 1032.0));
        let frame = frame_at(anchor, 200.0, 70.0);
        assert_eq!(frame, bounds(860.0, 962.0, 200.0, 70.0));
    }

    #[test]
    fn keeps_off_an_auto_hidden_taskbar() {
        // Auto-hide: the work area is the whole monitor; the bar's rect
        // keeps its size at the edge it slides from.
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let bar = bounds(0.0, 1032.0, 1920.0, 48.0);
        let anchor = taskbar_anchor(screen, screen, Some(bar));
        assert_eq!(anchor.edge, AmbientAnchor::Bottom);
        assert_eq!(anchor.y, 1032.0);
    }

    #[test]
    fn hangs_under_a_top_taskbar() {
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let work = bounds(0.0, 48.0, 1920.0, 1032.0);
        let bar = bounds(0.0, 0.0, 1920.0, 48.0);
        let anchor = taskbar_anchor(work, screen, Some(bar));
        assert_eq!(anchor.edge, AmbientAnchor::Top);
        assert_eq!((anchor.x, anchor.y), (960.0, 48.0));
    }

    #[test]
    fn sits_bottom_centre_of_the_work_area_beside_a_side_taskbar() {
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let work = bounds(62.0, 0.0, 1858.0, 1080.0);
        let bar = bounds(0.0, 0.0, 62.0, 1080.0);
        let anchor = taskbar_anchor(work, screen, Some(bar));
        assert_eq!(anchor.edge, AmbientAnchor::Bottom);
        assert_eq!((anchor.x, anchor.y), (991.0, 1080.0));
    }

    #[test]
    fn scales_with_mixed_dpi_and_negative_origins() {
        // A 150% monitor left of the primary one, with a bottom taskbar.
        let screen = bounds(-2880.0, 0.0, 2880.0, 1620.0);
        let work = bounds(-2880.0, 0.0, 2880.0, 1548.0);
        let anchor = taskbar_anchor(work, screen, Some(bounds(-2880.0, 1548.0, 2880.0, 72.0)));
        assert_eq!((anchor.x, anchor.y), (-1440.0, 1548.0));
        assert_eq!(frame_at(anchor, 300.0, 105.0).x, -1590.0);
    }

    #[test]
    fn assumes_a_bottom_bar_without_the_shell() {
        let screen = bounds(0.0, 0.0, 1920.0, 1080.0);
        let anchor = taskbar_anchor(screen, screen, None);
        assert_eq!(anchor.edge, AmbientAnchor::Bottom);
        assert_eq!(anchor.y, 1080.0);
    }
}
