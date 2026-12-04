//! The ambient surface: one small always-on-top window that speaks only while
//! something is live or just happened. On a notched Mac it is a true-black
//! extension of the notch; elsewhere it is a dark pill under the menu bar or
//! above the taskbar.
//!
//! The page owns the shape and its springs. Rust only places the window: the
//! page asks for a size with [`fit_ambient`], and Rust anchors that size to
//! the notch, menu bar or taskbar of the display under the pointer. While it
//! shows more than the bare notch it stays on that display; once the pointer
//! settles on another, Rust tells the page, which hides and refits there.

// `panel_event!` handler signatures must spell out `-> ()`.
#![cfg_attr(target_os = "macos", allow(clippy::unused_unit))]

use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Emitter, Manager};

use super::audio_level::{set_surface_visible, LevelSurface};
use super::error::CommandError;
use super::pointer_display::{display_containing, set_following, Follower};
use super::tray_panel::Bounds;
#[cfg(any(not(target_os = "macos"), test))]
use super::tray_panel::{bar_edge, panel_area, Edge};

pub const WINDOW_AMBIENT: &str = "ambient";
/// Rust → page: the pointer entered (`true`) or left (`false`) the window.
#[cfg(target_os = "macos")]
pub const HOVER_EVENT: &str = "ambient:hover";
/// Rust → page: the pointer settled on another display while the surface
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
    Notch { width: f64, height: f64 },
    /// No notch: a floating pill hung off the menu bar or the taskbar.
    Pill { anchor: AmbientAnchor },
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

/// One display as the ambient surface sees it. `frame` identifies the
/// display; `anchor` is in the display's own top-left space on macOS and in
/// physical pixels elsewhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub frame: Bounds,
    pub display: AmbientDisplay,
    pub anchor: Anchor,
    pub scale: f64,
}

/// The display the window is on, the display the page was last told about,
/// and whether it shows more than the bare notch.
#[derive(Debug, Default)]
pub struct Placement {
    screen: Option<Bounds>,
    display: Option<AmbientDisplay>,
    following: bool,
}

/// Where the window sits now.
#[derive(Default)]
pub struct AmbientPlacement(Mutex<Placement>);

/// Picks the display a `width` × `height` fit lands on and records it.
/// Returns the target's index and whether to show the window.
///
/// An empty fit goes home, to the notched screen if there is one, so an
/// idle Mac rests on its notch. The bare notch stays on its screen, and a
/// shown surface stays where it is until the pointer watch moves it.
/// Anything else appears under the pointer. When that display differs from
/// the one the page drew for, the window stays hidden and the page learns
/// the new display, then fits again.
pub fn choose(
    placement: &mut Placement,
    targets: &[Target],
    pointer: usize,
    width: f64,
    height: f64,
) -> (usize, bool) {
    let empty = width <= 0.0 || height <= 0.0;
    let pinned = placement
        .screen
        .and_then(|screen| targets.iter().position(|t| t.frame == screen));
    let rest =
        pinned.is_some_and(|i| targets[i].display == AmbientDisplay::Notch { width, height });
    let index = if empty {
        targets
            .iter()
            .position(|t| matches!(t.display, AmbientDisplay::Notch { .. }))
            .unwrap_or(pointer)
    } else if rest || placement.following {
        pinned.unwrap_or(pointer)
    } else {
        pointer
    };
    let target = targets[index];
    let show = !empty && placement.display == Some(target.display);
    *placement = Placement {
        screen: Some(target.frame),
        display: Some(target.display),
        following: show && !rest,
    };
    (index, show)
}

/// Tells the page when the pointer has settled on a display other than the
/// one a shown surface is on.
pub fn follow(app: &AppHandle, to: Bounds) {
    let moved = app
        .state::<AmbientPlacement>()
        .0
        .lock()
        .is_ok_and(|p| p.following && p.screen != Some(to));
    if moved {
        let _ = app.emit_to(WINDOW_AMBIENT, DISPLAY_EVENT, ());
    }
}

/// Records a fit's choice, so the pointer watch runs while the surface
/// shows more than the bare notch.
fn place(
    app: &AppHandle,
    targets: &[Target],
    pointer: usize,
    width: f64,
    height: f64,
) -> (Target, bool) {
    let state = app.state::<AmbientPlacement>();
    let mut placement = state.0.lock().unwrap_or_else(PoisonError::into_inner);
    let (index, show) = choose(&mut placement, targets, pointer, width, height);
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
        with: {
            tracking_area: {
                options: tauri_nspanel::TrackingAreaOptions::new()
                    .active_always()
                    .mouse_entered_and_exited(),
                auto_resize: true
            }
        }
    })

    panel_event!(AmbientPanelEvents {})
}

/// Turns the configured `ambient` window into a non-activating panel above
/// the menu bar that follows every Space, and forwards hover to the page.
/// The panel never becomes key, so WebKit's own hover tracking can't be
/// trusted in it; a native tracking area reports enter and exit instead.
/// Runs once from the setup hook, on the main thread.
pub fn install(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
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
        let handler = AmbientPanelEvents::new();
        let hover = |app: AppHandle, inside: bool| {
            move |_: &tauri_nspanel::objc2_app_kit::NSEvent| {
                let _ = app.emit_to(WINDOW_AMBIENT, HOVER_EVENT, inside);
            }
        };
        handler.on_mouse_entered(hover(app.clone(), true));
        handler.on_mouse_exited(hover(app.clone(), false));
        panel.set_event_handler(Some(handler.as_ref()));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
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
        frame,
        display,
        anchor,
        scale: 1.0,
    }
}

/// Fits the panel and returns the display it fitted for and whether it
/// shows.
#[cfg(target_os = "macos")]
fn fit_panel(app: &AppHandle, width: f64, height: f64) -> Option<(AmbientDisplay, bool)> {
    use tauri_nspanel::objc2_app_kit::{NSEvent, NSScreen, NSStatusBar};
    use tauri_nspanel::objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
    use tauri_nspanel::ManagerExt;
    let mtm = MainThreadMarker::new()?;
    let panel = app.get_webview_panel(WINDOW_AMBIENT).ok()?;
    // The first screen holds the menu bar; with separate Spaces every
    // screen has its own.
    let separate = NSScreen::screensHaveSeparateSpaces(mtm);
    let thickness = NSStatusBar::systemStatusBar().thickness();
    let targets: Vec<Target> = NSScreen::screens(mtm)
        .iter()
        .enumerate()
        .map(|(i, screen)| screen_target(&screen, i == 0 || separate, thickness))
        .collect();
    let mouse = NSEvent::mouseLocation();
    let pointer = display_containing(targets.iter().map(|t| t.frame), mouse.x, mouse.y)?;
    let (target, show) = place(app, &targets, pointer, width, height);
    if !show {
        panel.hide();
        return Some((target.display, false));
    }
    let local = frame_at(target.anchor, width, height);
    let screen = target.frame;
    // One atomic frame change, so the window never shows a moved-but-not-
    // resized state.
    panel.as_panel().setFrame_display(
        NSRect::new(
            NSPoint::new(screen.x + local.x, screen.bottom() - local.y - local.height),
            NSSize::new(local.width, local.height),
        ),
        true,
    );
    panel.show();
    Some((target.display, true))
}

#[cfg(not(target_os = "macos"))]
fn fit_window(
    app: &AppHandle,
    width: f64,
    height: f64,
) -> Result<(AmbientDisplay, bool), CommandError> {
    use super::pointer_display::read;
    use super::tray_panel::primary_taskbar;
    use tauri::{PhysicalPosition, PhysicalSize};
    let internal = |message: &str| CommandError::Internal {
        message: message.into(),
    };
    let window = app
        .get_webview_window(WINDOW_AMBIENT)
        .ok_or_else(|| internal("no ambient window"))?;
    let (screens, cursor) = read(app).ok_or_else(|| internal("no displays"))?;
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
                frame: screen.frame,
                display: AmbientDisplay::Pill {
                    anchor: anchor.edge,
                },
                anchor,
                scale: screen.scale,
            }
        })
        .collect();
    let pointer = display_containing(targets.iter().map(|t| t.frame), cursor.0, cursor.1)
        .ok_or_else(|| internal("no displays"))?;
    let (target, show) = place(app, &targets, pointer, width, height);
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

/// Places the ambient window as a `width` × `height` envelope in logical
/// points, hung from a display's notch, menu bar or taskbar, and shows it.
/// A surface appears on the display under the pointer and stays there while
/// shown. An empty envelope hides it. `levels` says whether the fitted face
/// draws the live level, which streams only while it does. Returns the
/// display this fit was placed for; when it is not the one the page drew
/// for, the window stays hidden.
#[tauri::command]
#[specta::specta]
pub async fn fit_ambient(
    app: AppHandle,
    width: f64,
    height: f64,
    levels: bool,
) -> Result<AmbientDisplay, CommandError> {
    #[cfg(target_os = "macos")]
    let (display, shown) = {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let _ = tx.send(fit_panel(&handle, width, height));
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
    let (display, shown) = fit_window(&app, width, height)?;
    set_surface_visible(&app, LevelSurface::Ambient, shown && levels);
    Ok(display)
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

    /// A notched laptop and an external display to its right.
    fn desk() -> [Target; 2] {
        let anchor = Anchor {
            x: 0.0,
            y: 0.0,
            edge: AmbientAnchor::Top,
        };
        [
            Target {
                frame: bounds(0.0, 0.0, 1512.0, 982.0),
                display: NOTCHED,
                anchor,
                scale: 1.0,
            },
            Target {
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
            screen: Some(targets[1].frame),
            display: Some(MENU_PILL),
            following: true,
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
            screen: Some(bounds(-1920.0, 0.0, 1920.0, 1080.0)),
            display: Some(MENU_PILL),
            following: true,
        };
        assert_eq!(choose(&mut placement, &targets, 1, 200.0, 32.0), (1, true));
    }

    #[test]
    fn without_a_notch_home_is_under_the_pointer() {
        let [_, external] = desk();
        let left = Target {
            frame: bounds(-1920.0, 0.0, 1920.0, 1080.0),
            ..external
        };
        let targets = [external, left];
        let mut placement = Placement::default();
        assert_eq!(choose(&mut placement, &targets, 1, 0.0, 0.0), (1, false));
        assert_eq!(choose(&mut placement, &targets, 1, 200.0, 32.0), (1, true));
    }
}
