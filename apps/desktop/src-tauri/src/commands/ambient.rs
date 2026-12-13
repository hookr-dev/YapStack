//! The ambient surface: one small always-on-top window that speaks only while
//! something is live or just happened. On a notched Mac it is a true-black
//! extension of the notch; elsewhere it is a dark pill under the menu bar or
//! above the taskbar.
//!
//! The page owns the shape and its springs. Rust only places the window: the
//! page asks for a size with [`fit_ambient`], and Rust anchors that size to
//! the notch, menu bar or taskbar of the display the user works on. While it
//! shows more than the bare notch it stays on that display; once the user
//! settles on another, Rust tells the page, which hides and refits there.
//! Displays are told apart by ID, so a rearrangement doesn't move it, and
//! when a display comes or goes [`refit`] repeats the last fit.
//!
//! The window can be larger than the shape it draws, so it lets the pointer
//! through by default. The page reports the shape's rect with each fit; Rust
//! hit-tests the pointer against it, takes clicks only inside it, and reports
//! hover with a little hysteresis. On macOS mouse-moved monitors drive the
//! hit test; elsewhere a short poll does while the window shows a shape.

use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Emitter, Manager};

use super::audio_level::{set_surface_visible, LevelSurface};
use super::error::CommandError;
#[cfg(target_os = "macos")]
use super::pointer_display::focus_now;
use super::pointer_display::{read_active, set_following, Focus, Follower, ScreenId};
use super::tray_panel::Bounds;
#[cfg(any(not(target_os = "macos"), test))]
use super::tray_panel::{bar_edge, panel_area, Edge};

pub const WINDOW_AMBIENT: &str = "ambient";
/// Rust → page: the pointer entered (`true`) or left (`false`) the shape.
pub const HOVER_EVENT: &str = "ambient:hover";
/// Rust → page: the user settled on another display while the surface
/// showed more than the bare notch.
pub const DISPLAY_EVENT: &str = "ambient:display-changed";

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

/// What a display offers the ambient surface.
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
const HOVER_SLACK: f64 = 4.0;

/// Where the pointer stands against the shape: `over` is the hover the page
/// sees, `inside` decides whether the window takes clicks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PointerHit {
    pub over: bool,
    pub inside: bool,
}

/// Hit-tests a window-local point against the shape's rect. Hover starts
/// inside the rect and ends only past it plus [`HOVER_SLACK`]; clicks are
/// taken only strictly inside it. No rect (a hidden window) hits nothing.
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
/// it at the last reconcile. Off macOS the rect is in logical points over a
/// window placed in physical pixels at `scale`, and `polling` says the
/// pointer poll is running.
#[derive(Default)]
struct Pointer {
    rect: Option<Bounds>,
    hit: PointerHit,
    #[cfg(not(target_os = "macos"))]
    scale: f64,
    #[cfg(not(target_os = "macos"))]
    polling: bool,
}

#[derive(Default)]
pub struct AmbientPointer(std::sync::Mutex<Pointer>);

/// How often the pointer is read off macOS while the window shows a shape.
/// No system monitor reports pointer moves there, so a poll drives the hit
/// test; it runs only while there is a shape to hit.
#[cfg(not(target_os = "macos"))]
const POINTER_POLL: std::time::Duration = std::time::Duration::from_millis(33);

/// A physical screen point in a window's logical top-left space.
#[cfg(any(not(target_os = "macos"), test))]
pub fn window_point(cursor: (f64, f64), origin: (f64, f64), scale: f64) -> (f64, f64) {
    ((cursor.0 - origin.0) / scale, (cursor.1 - origin.1) / scale)
}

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

/// How far a menu-bar pill hangs below its screen's top: under the menu
/// bar, under where a hidden menu bar slides in, or from the top edge of a
/// screen that has no menu bar (a secondary display while "Displays have
/// separate Spaces" is off).
#[cfg(any(target_os = "macos", test))]
pub fn menu_bar_inset(gap: f64, has_menu_bar: bool, bar_thickness: f64) -> f64 {
    if gap > 0.0 {
        gap
    } else if has_menu_bar {
        bar_thickness
    } else {
        0.0
    }
}

/// One display as the ambient surface sees it. `id` identifies the
/// display; `anchor` is in the display's own top-left space on macOS and in
/// physical pixels elsewhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub id: ScreenId,
    pub frame: Bounds,
    pub display: AmbientDisplay,
    pub anchor: Anchor,
    pub scale: f64,
}

/// The display the window is on, the display the page was last told about,
/// and whether it shows more than the bare notch. On macOS also the last
/// fit, which a change of displays repeats.
#[derive(Debug, Default)]
pub struct Placement {
    screen: Option<ScreenId>,
    display: Option<AmbientDisplay>,
    following: bool,
    #[cfg(target_os = "macos")]
    fit: Option<Fit>,
}

/// A fit the page asked for.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy)]
struct Fit {
    width: f64,
    height: f64,
    levels: bool,
    hit: Option<WindowRect>,
}

/// Where the window sits now.
#[derive(Default)]
pub struct AmbientPlacement(Mutex<Placement>);

/// Picks the display a fit whose shape is `width` × `height` lands on and
/// records it. Returns the target's index and whether to show the window.
///
/// An empty fit goes home, to the notched screen if there is one, so an
/// idle Mac rests on its notch. The bare notch stays on its screen, and a
/// shown surface stays where it is until the follow watch moves it.
/// Anything else appears on `active`, the display the user works on. When
/// that display differs from the one the page drew for, the window stays
/// hidden and the page learns the new display, then fits again.
pub fn choose(
    placement: &mut Placement,
    targets: &[Target],
    active: usize,
    width: f64,
    height: f64,
) -> (usize, bool) {
    let empty = width <= 0.0 || height <= 0.0;
    let pinned = placement
        .screen
        .and_then(|screen| targets.iter().position(|t| t.id == screen));
    let rest = pinned.is_some_and(|i| is_bare_notch(targets[i].display, width, height));
    let index = if empty {
        targets
            .iter()
            .position(|t| matches!(t.display, AmbientDisplay::Notch { .. }))
            .unwrap_or(active)
    } else if rest || placement.following {
        pinned.unwrap_or(active)
    } else {
        active
    };
    let target = targets[index];
    let show = !empty && placement.display == Some(target.display);
    placement.screen = Some(target.id);
    placement.display = Some(target.display);
    placement.following = show && !rest;
    (index, show)
}

/// Whether a `width` × `height` shape is exactly `display`'s notch. Within
/// half a point, so a fractional notch survives the trip through the page.
fn is_bare_notch(display: AmbientDisplay, width: f64, height: f64) -> bool {
    matches!(display, AmbientDisplay::Notch { width: w, height: h }
        if (w - width).abs() < 0.5 && (h - height).abs() < 0.5)
}

/// Tells the page when the user has settled on a display other than the
/// one a shown surface is on.
pub fn follow(app: &AppHandle, to: ScreenId) {
    let moved = app
        .state::<AmbientPlacement>()
        .0
        .lock()
        .is_ok_and(|p| p.following && p.screen != Some(to));
    if moved {
        let _ = app.emit_to(WINDOW_AMBIENT, DISPLAY_EVENT, ());
    }
}

/// Records a fit's choice, so the follow watch runs while the surface
/// shows more than the bare notch. The window can be larger than what it
/// draws, so the choice goes by the shape's size, `hit`, when the page
/// gives one.
fn place(
    app: &AppHandle,
    targets: &[Target],
    active: usize,
    width: f64,
    height: f64,
    hit: Option<WindowRect>,
) -> (Target, bool) {
    let (width, height) = match hit {
        Some(hit) if width > 0.0 && height > 0.0 => (hit.width, hit.height),
        _ => (width, height),
    };
    let state = app.state::<AmbientPlacement>();
    let mut placement = state.0.lock().unwrap_or_else(PoisonError::into_inner);
    let (index, show) = choose(&mut placement, targets, active, width, height);
    let following = placement.following;
    drop(placement);
    set_following(app, Follower::Ambient, following);
    (targets[index], show)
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
    app.manage(AmbientPointer::default());
    #[cfg(target_os = "macos")]
    {
        use block2::RcBlock;
        use std::ptr::NonNull;
        use tauri_nspanel::objc2_app_kit::{NSEvent, NSEventMask};
        use tauri_nspanel::{CollectionBehavior, PanelLevel, StyleMask, WebviewWindowExt};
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
    let mut pointer = state.0.lock().unwrap_or_else(PoisonError::into_inner);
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

/// The display a notched or plain screen offers, in AppKit's global space.
/// `has_menu_bar` says whether this screen carries a menu bar.
#[cfg(target_os = "macos")]
fn screen_target(
    screen: &tauri_nspanel::objc2_app_kit::NSScreen,
    has_menu_bar: bool,
    bar_thickness: f64,
) -> Target {
    use super::pointer_display::appkit_bounds;
    let frame = appkit_bounds(screen.frame());
    let local = Bounds {
        x: 0.0,
        y: 0.0,
        width: frame.width,
        height: frame.height,
    };
    let notch = notch_rect(
        local,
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
            let visible = appkit_bounds(screen.visibleFrame());
            let gap = frame.bottom() - visible.bottom();
            (
                AmbientDisplay::Pill {
                    anchor: AmbientAnchor::Top,
                },
                Anchor {
                    x: local.width / 2.0,
                    y: menu_bar_inset(gap, has_menu_bar, bar_thickness),
                    edge: AmbientAnchor::Top,
                },
            )
        }
    };
    Target {
        id: super::pointer_display::screen_id(screen),
        frame,
        display,
        anchor,
        scale: 1.0,
    }
}

/// Every screen as a target. Main thread only.
#[cfg(target_os = "macos")]
fn targets() -> Option<Vec<Target>> {
    use tauri_nspanel::objc2_app_kit::{NSScreen, NSStatusBar};
    use tauri_nspanel::objc2_foundation::MainThreadMarker;
    let mtm = MainThreadMarker::new()?;
    // The first screen holds the menu bar; with separate Spaces every
    // screen has its own.
    let separate = NSScreen::screensHaveSeparateSpaces(mtm);
    let thickness = NSStatusBar::systemStatusBar().thickness();
    Some(
        NSScreen::screens(mtm)
            .iter()
            .enumerate()
            .map(|(i, screen)| screen_target(&screen, i == 0 || separate, thickness))
            .collect(),
    )
}

/// Every screen as a target, and the index of the one the user works on,
/// recording `focus` with it. Main thread only.
#[cfg(target_os = "macos")]
fn screen_targets(app: &AppHandle, focus: Focus<Bounds>) -> Option<(Vec<Target>, usize)> {
    let targets = targets()?;
    let (_, _, active) = read_active(app, focus)?;
    let index = targets.iter().position(|t| t.id == active.id)?;
    Some((targets, index))
}

/// Fits the panel, records the fit, and returns the display it fitted for
/// and whether it shows.
#[cfg(target_os = "macos")]
fn fit_panel(app: &AppHandle, fit: Fit) -> Option<(AmbientDisplay, bool)> {
    use tauri_nspanel::objc2_foundation::{NSPoint, NSRect, NSSize};
    use tauri_nspanel::ManagerExt;
    let Fit {
        width, height, hit, ..
    } = fit;
    let panel = app.get_webview_panel(WINDOW_AMBIENT).ok()?;
    // Every spring step fits; app switches report focus without a read here.
    let (targets, active) = screen_targets(app, Focus::Unread)?;
    let (target, show) = place(app, &targets, active, width, height, hit);
    app.state::<AmbientPlacement>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .fit = Some(fit);
    if let Some(state) = app.try_state::<AmbientPointer>() {
        let mut pointer = state.0.lock().unwrap_or_else(PoisonError::into_inner);
        pointer.rect = hit.filter(|_| show).map(Bounds::from);
    }
    if !show {
        panel.hide();
        reconcile_pointer(app);
        return Some((target.display, false));
    }
    let local = frame_at(target.anchor, width, height);
    let screen = target.frame;
    let rect = NSRect::new(
        NSPoint::new(screen.x + local.x, screen.bottom() - local.y - local.height),
        NSSize::new(local.width, local.height),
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
    Some((target.display, true))
}

/// Whether any display has a notch. Main thread only.
#[cfg(target_os = "macos")]
pub fn any_notch() -> bool {
    targets().is_some_and(|targets| {
        targets
            .iter()
            .any(|t| matches!(t.display, AmbientDisplay::Notch { .. }))
    })
}

/// Fits the panel again to the displays as they are now, after one was
/// added, removed or rearranged. The surface keeps its display by ID; when
/// its display is gone it moves to the user's, and when that is not the
/// display the page drew for, the page learns it as after a move. Does
/// nothing before the page's first fit. Main thread only.
#[cfg(target_os = "macos")]
pub fn refit(app: &AppHandle) {
    let Some(state) = app.try_state::<AmbientPlacement>() else {
        return;
    };
    let (fit, drawn) = {
        let placement = state.0.lock().unwrap_or_else(PoisonError::into_inner);
        (placement.fit, placement.display)
    };
    let Some(fit) = fit else {
        return;
    };
    let Some((display, shown)) = fit_panel(app, fit) else {
        return;
    };
    set_surface_visible(app, LevelSurface::Ambient, shown && fit.levels);
    if drawn != Some(display) {
        let _ = app.emit_to(WINDOW_AMBIENT, DISPLAY_EVENT, ());
    }
}

#[cfg(not(target_os = "macos"))]
fn internal(message: &str) -> CommandError {
    CommandError::Internal {
        message: message.into(),
    }
}

/// Every display as a target, and the index of the one the user works on.
#[cfg(not(target_os = "macos"))]
fn screen_targets(app: &AppHandle) -> Result<(Vec<Target>, usize), CommandError> {
    use super::tray_panel::primary_taskbar;
    let (screens, _, active) =
        read_active(app, Focus::Unread).ok_or_else(|| internal("no displays"))?;
    // The shell reports only the primary taskbar's rect. Another display's
    // taskbar is outside its work area, so the pill rests above a bottom one.
    let taskbar = primary_taskbar();
    let targets: Vec<Target> = screens
        .iter()
        .map(|screen| {
            let bar = taskbar.filter(|bar| {
                let (x, y) = bar.center();
                screen.frame.contains(x, y)
            });
            let anchor = taskbar_anchor(screen.visible, screen.frame, bar);
            Target {
                id: screen.id,
                frame: screen.frame,
                display: AmbientDisplay::Pill {
                    anchor: anchor.edge,
                },
                anchor,
                scale: screen.scale,
            }
        })
        .collect();
    let index = targets
        .iter()
        .position(|t| t.id == active.id)
        .ok_or_else(|| internal("no displays"))?;
    Ok((targets, index))
}

#[cfg(not(target_os = "macos"))]
fn fit_window(
    app: &AppHandle,
    width: f64,
    height: f64,
    hit: Option<WindowRect>,
) -> Result<(AmbientDisplay, bool), CommandError> {
    use tauri::{PhysicalPosition, PhysicalSize};
    let window = app
        .get_webview_window(WINDOW_AMBIENT)
        .ok_or_else(|| internal("no ambient window"))?;
    let (targets, active) = screen_targets(app)?;
    let (target, show) = place(app, &targets, active, width, height, hit);
    watch_pointer(app, hit.filter(|_| show).map(Bounds::from), target.scale);
    if !show {
        let _ = window.hide();
        return Ok((target.display, false));
    }
    let frame = frame_at(target.anchor, width * target.scale, height * target.scale);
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
    Ok((target.display, true))
}

/// Records the shape's rect for the hit test and starts the pointer poll
/// when there is a shape to hit. A window starting the poll lets the pointer
/// through until the first reading says it is over the shape.
#[cfg(not(target_os = "macos"))]
fn watch_pointer(app: &AppHandle, rect: Option<Bounds>, scale: f64) {
    let Some(state) = app.try_state::<AmbientPointer>() else {
        return;
    };
    let mut pointer = state.0.lock().unwrap_or_else(PoisonError::into_inner);
    pointer.rect = rect;
    pointer.scale = scale;
    if rect.is_none() || pointer.polling {
        return;
    }
    pointer.polling = true;
    pointer.hit = PointerHit::default();
    drop(pointer);
    if let Some(window) = app.get_webview_window(WINDOW_AMBIENT) {
        let _ = window.set_ignore_cursor_events(true);
    }
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("ambient-pointer".into())
        .spawn(move || poll_pointer(handle))
        .is_ok();
    if !spawned {
        state
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .polling = false;
        if let Some(window) = app.get_webview_window(WINDOW_AMBIENT) {
            let _ = window.set_ignore_cursor_events(false);
        }
    }
}

/// Hit-tests the pointer against the shape's rect until the window no
/// longer shows one, letting the window take clicks only inside it and
/// telling the page when hover changes, as [`reconcile_pointer`] does on
/// macOS.
#[cfg(not(target_os = "macos"))]
fn poll_pointer(app: AppHandle) {
    loop {
        std::thread::sleep(POINTER_POLL);
        let Some(window) = app.get_webview_window(WINDOW_AMBIENT) else {
            return;
        };
        let reading = match (app.cursor_position(), window.outer_position()) {
            (Ok(cursor), Ok(origin)) => Some((
                (cursor.x, cursor.y),
                (f64::from(origin.x), f64::from(origin.y)),
            )),
            _ => None,
        };
        let state = app.state::<AmbientPointer>();
        let mut pointer = state.0.lock().unwrap_or_else(PoisonError::into_inner);
        let hit = match reading {
            Some((cursor, origin)) => {
                let (x, y) = window_point(cursor, origin, pointer.scale);
                hit_test(pointer.hit.over, pointer.rect, x, y)
            }
            None => PointerHit::default(),
        };
        let was = std::mem::replace(&mut pointer.hit, hit);
        let done = pointer.rect.is_none();
        if done {
            pointer.polling = false;
        }
        drop(pointer);
        if hit.inside != was.inside {
            let _ = window.set_ignore_cursor_events(!hit.inside);
        }
        if hit.over != was.over {
            let _ = app.emit_to(WINDOW_AMBIENT, HOVER_EVENT, hit.over);
        }
        if done {
            return;
        }
    }
}

/// Places the ambient window as a `width` × `height` envelope in logical
/// points, hung from a display's notch, menu bar or taskbar, and shows it.
/// A surface appears on the display the user works on and stays there while
/// shown. An empty envelope hides it. `levels` says whether the fitted face
/// draws the live level, which streams only while it does. `hit` is the rect
/// the page draws in, in the window's top-left space: the window takes
/// clicks and reports hover only there, and a fit whose `hit` is exactly a
/// notch is the bare notch at rest. Returns the display this fit was placed
/// for; when it is not the one the page drew for, the window stays hidden.
#[tauri::command]
#[specta::specta]
pub async fn fit_ambient(
    app: AppHandle,
    width: f64,
    height: f64,
    levels: bool,
    hit: Option<WindowRect>,
) -> Result<AmbientDisplay, CommandError> {
    #[cfg(target_os = "macos")]
    let (display, shown) = {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let handle = app.clone();
        let fit = Fit {
            width,
            height,
            levels,
            hit,
        };
        app.run_on_main_thread(move || {
            let _ = tx.send(fit_panel(&handle, fit));
        })
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })?;
        rx.await
            .ok()
            .flatten()
            .ok_or_else(|| CommandError::Internal {
                message: "the ambient panel or the screens are missing".into(),
            })?
    };
    #[cfg(not(target_os = "macos"))]
    let (display, shown) = fit_window(&app, width, height, hit)?;
    set_surface_visible(&app, LevelSurface::Ambient, shown && levels);
    Ok(display)
}

/// The display the user works on, where the surface would appear now. Main
/// asks as a dictation starts on macOS: a notch shows the dictation in its
/// wings, any other display uses the dictation pill. Reads the screens only;
/// the window and its placement are untouched. Elsewhere there is no notch,
/// so main never asks and this reports an error.
#[tauri::command]
#[specta::specta]
pub async fn active_ambient_display(app: AppHandle) -> Result<AmbientDisplay, CommandError> {
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let _ = tx
                .send(screen_targets(&handle, focus_now()).map(|(targets, i)| targets[i].display));
        })
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })?;
        rx.await
            .ok()
            .flatten()
            .ok_or_else(|| CommandError::Internal {
                message: "the screens are missing".into(),
            })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err(CommandError::Internal {
            message: "only macOS has a notch to show a dictation in".into(),
        })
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
    fn reads_the_pointer_in_the_windows_own_points() {
        // A 150% display left of the primary one: the window's origin and
        // the pointer are physical pixels, the shape's rect logical points.
        let (x, y) = window_point((-1500.0, 1400.0), (-1590.0, 1338.0), 1.5);
        assert_eq!((x, y), (60.0, 41.333_333_333_333_336));
        let drawer = Some(bounds(24.0, 24.0, 440.0, 200.0));
        assert!(hit_test(false, drawer, x, y).inside);
        // The shadow pad beside the drawer lets clicks through.
        let (x, y) = window_point((-1560.0, 1400.0), (-1590.0, 1338.0), 1.5);
        assert_eq!(hit_test(false, drawer, x, y), PointerHit::default());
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

    #[test]
    fn hangs_from_a_menu_bar_a_hidden_one_or_the_top_edge() {
        assert_eq!(menu_bar_inset(25.0, true, 24.0), 25.0);
        // Menu bar set to hide: hang under where it slides in.
        assert_eq!(menu_bar_inset(0.0, true, 24.0), 24.0);
        // A secondary display without separate Spaces has no menu bar.
        assert_eq!(menu_bar_inset(0.0, false, 24.0), 0.0);
    }

    const NOTCHED: AmbientDisplay = AmbientDisplay::Notch {
        width: 191.0,
        height: 32.0,
    };
    const MENU_PILL: AmbientDisplay = AmbientDisplay::Pill {
        anchor: AmbientAnchor::Top,
    };

    const LAPTOP: ScreenId = ScreenId::Display(1);
    const EXTERNAL: ScreenId = ScreenId::Display(2);

    /// A notched laptop and an external display to its right.
    fn desk() -> [Target; 2] {
        let anchor = Anchor {
            x: 0.0,
            y: 0.0,
            edge: AmbientAnchor::Top,
        };
        [
            Target {
                id: LAPTOP,
                frame: bounds(0.0, 0.0, 1512.0, 982.0),
                display: NOTCHED,
                anchor,
                scale: 1.0,
            },
            Target {
                id: EXTERNAL,
                frame: bounds(1512.0, 0.0, 2560.0, 1440.0),
                display: MENU_PILL,
                anchor,
                scale: 1.0,
            },
        ]
    }

    #[test]
    fn idles_on_the_notch_wherever_the_pointer_is() {
        let targets = desk();
        let mut placement = Placement::default();
        // The page learns the display with an empty fit: home, the notch.
        assert_eq!(choose(&mut placement, &targets, 1, 0.0, 0.0), (0, false));
        // The bare notch rests there even with the pointer on the external
        // display, and doesn't follow it.
        assert_eq!(choose(&mut placement, &targets, 1, 191.0, 32.0), (0, true));
        assert!(!placement.following);
    }

    #[test]
    fn a_fractional_notch_still_rests_without_following() {
        // A 1800-pt screen whose notch gap isn't a whole number of points.
        let [mut laptop, external] = desk();
        laptop.display = AmbientDisplay::Notch {
            width: 224.5,
            height: 38.0,
        };
        let targets = [laptop, external];
        let mut placement = Placement::default();
        choose(&mut placement, &targets, 0, 0.0, 0.0);
        // The page's shape is the notch, though its window is wider and
        // rounded up: the bare notch, pinned, with no pointer watch.
        assert_eq!(choose(&mut placement, &targets, 1, 224.5, 38.0), (0, true));
        assert!(!placement.following);
        assert!(is_bare_notch(laptop.display, 224.500_000_1, 38.0));
        // Wings are not the bare notch.
        assert!(!is_bare_notch(laptop.display, 304.5, 38.0));
    }

    #[test]
    fn appears_under_the_pointer_and_stays_while_shown() {
        let targets = desk();
        let mut placement = Placement::default();
        choose(&mut placement, &targets, 1, 0.0, 0.0);
        choose(&mut placement, &targets, 1, 191.0, 32.0);
        // Recording starts with the pointer on the external display: the
        // wings drawn for the notch don't show; the page learns the pill.
        assert_eq!(choose(&mut placement, &targets, 1, 271.0, 32.0), (1, false));
        assert_eq!(placement.display, Some(MENU_PILL));
        // Its refit for the pill shows there, and follows from now on.
        assert_eq!(choose(&mut placement, &targets, 1, 200.0, 32.0), (1, true));
        assert!(placement.following);
        // The pointer wanders back: the surface stays until it is moved.
        assert_eq!(choose(&mut placement, &targets, 0, 220.0, 32.0), (1, true));
    }

    #[test]
    fn a_move_hides_goes_home_and_reappears_under_the_pointer() {
        let targets = desk();
        let mut placement = Placement {
            screen: Some(EXTERNAL),
            display: Some(MENU_PILL),
            following: true,
            ..Placement::default()
        };
        // The page answers the display change with an empty fit.
        assert_eq!(choose(&mut placement, &targets, 0, 0.0, 0.0), (0, false));
        assert!(!placement.following);
        // It redraws for the notch and shows on the laptop.
        assert_eq!(choose(&mut placement, &targets, 0, 271.0, 32.0), (0, true));
        assert!(placement.following);
    }

    #[test]
    fn a_disconnected_display_hands_over_to_the_pointer() {
        let targets = desk();
        let mut placement = Placement {
            screen: Some(ScreenId::Display(3)),
            display: Some(MENU_PILL),
            following: true,
            ..Placement::default()
        };
        assert_eq!(choose(&mut placement, &targets, 1, 200.0, 32.0), (1, true));
    }

    #[test]
    fn a_dictation_stays_in_the_notch_when_the_external_display_becomes_main() {
        let targets = desk();
        let mut placement = Placement::default();
        choose(&mut placement, &targets, 0, 0.0, 0.0);
        assert_eq!(choose(&mut placement, &targets, 0, 271.0, 32.0), (0, true));
        // The external display becomes main: AppKit lists it first, at the
        // origin, and the laptop moves to its left.
        let [laptop, external] = desk();
        let rearranged = [
            Target {
                frame: bounds(0.0, 0.0, 2560.0, 1440.0),
                ..external
            },
            Target {
                frame: bounds(-1512.0, 0.0, 1512.0, 982.0),
                ..laptop
            },
        ];
        // Transcribing with the pointer on the external display: the wings
        // stay on the laptop, at its new place.
        assert_eq!(
            choose(&mut placement, &rearranged, 0, 300.0, 32.0),
            (1, true)
        );
    }

    #[test]
    fn closing_the_lid_mid_dictation_hands_over_and_opening_it_comes_home() {
        let [laptop, external] = desk();
        let mut placement = Placement::default();
        choose(&mut placement, &[laptop, external], 0, 0.0, 0.0);
        assert_eq!(
            choose(&mut placement, &[laptop, external], 0, 271.0, 32.0),
            (0, true)
        );
        // The lid closes: only the external display is left, now main.
        let alone = [Target {
            frame: bounds(0.0, 0.0, 2560.0, 1440.0),
            ..external
        }];
        // The refit of the wings can't show them anywhere: hidden, and the
        // page learns the pill.
        assert_eq!(choose(&mut placement, &alone, 0, 271.0, 32.0), (0, false));
        assert_eq!(placement.display, Some(MENU_PILL));
        assert!(!placement.following);
        // The dictation moved to its own pill; the page hides and learns.
        assert_eq!(choose(&mut placement, &alone, 0, 0.0, 0.0), (0, false));
        // The lid opens: the laptop is back, and an empty fit goes home.
        let back = [
            alone[0],
            Target {
                frame: bounds(-1512.0, 0.0, 1512.0, 982.0),
                ..laptop
            },
        ];
        assert_eq!(choose(&mut placement, &back, 0, 0.0, 0.0), (1, false));
        assert_eq!(placement.display, Some(NOTCHED));
        assert_eq!(choose(&mut placement, &back, 0, 191.0, 32.0), (1, true));
    }

    #[test]
    fn a_display_plugged_in_beside_a_shown_pill_leaves_it_in_place() {
        let [_, external] = desk();
        let mut placement = Placement::default();
        choose(&mut placement, &[external], 0, 0.0, 0.0);
        assert_eq!(
            choose(&mut placement, &[external], 0, 200.0, 32.0),
            (0, true)
        );
        // A second display arrives and becomes main, listed first; the
        // pointer is on it.
        let second = Target {
            id: ScreenId::Display(3),
            frame: bounds(0.0, 0.0, 1920.0, 1080.0),
            ..external
        };
        let moved = Target {
            frame: bounds(1920.0, 0.0, 2560.0, 1440.0),
            ..external
        };
        assert_eq!(
            choose(&mut placement, &[second, moved], 0, 200.0, 32.0),
            (1, true)
        );
    }

    #[test]
    fn without_a_notch_home_is_under_the_pointer() {
        let [_, external] = desk();
        let left = Target {
            id: ScreenId::Display(3),
            frame: bounds(-1920.0, 0.0, 1920.0, 1080.0),
            ..external
        };
        let targets = [external, left];
        let mut placement = Placement::default();
        assert_eq!(choose(&mut placement, &targets, 1, 0.0, 0.0), (1, false));
        assert_eq!(choose(&mut placement, &targets, 1, 200.0, 32.0), (1, true));
    }

    #[test]
    fn a_recording_started_after_a_keyboard_switch_shows_where_the_user_went() {
        use super::super::pointer_display::{active_display, Recency, Screen};
        use std::time::{Duration, Instant};
        let targets = desk();
        let screens = targets.map(|t| Screen {
            id: t.id,
            frame: t.frame,
            visible: t.frame,
            scale: 1.0,
        });
        let mut recency = Recency::default();
        let mut placement = Placement::default();
        let laptop = (700.0, 500.0);
        let start = Instant::now();
        let on_laptop =
            active_display(&mut recency, &screens, laptop, Focus::Unread, start).unwrap();
        choose(&mut placement, &targets, on_laptop, 0.0, 0.0);
        choose(&mut placement, &targets, on_laptop, 191.0, 32.0);
        // Cmd-Tab to a window on the external display, pointer left behind.
        let window = bounds(1800.0, 200.0, 1200.0, 800.0);
        let switched = start + Duration::from_secs(2);
        active_display(
            &mut recency,
            &screens,
            laptop,
            Focus::Switched(window),
            switched,
        );
        // Recording starts: its wings drawn for the notch stay hidden, and
        // the page learns the external display's pill and shows there.
        let shown = start + Duration::from_secs(4);
        let active = active_display(&mut recency, &screens, laptop, Focus::Unread, shown).unwrap();
        assert_eq!(
            choose(&mut placement, &targets, active, 271.0, 32.0),
            (1, false)
        );
        assert_eq!(
            choose(&mut placement, &targets, active, 200.0, 32.0),
            (1, true)
        );
    }
}
