//! The display the user works on: capture indicators show on it, and while
//! one is shown it follows the user to another display once they have
//! settled there. The user is on whichever display the pointer or, on macOS,
//! the frontmost app's window moved to last, so switching apps or Spaces
//! from the keyboard counts as much as moving the mouse.
//!
//! Geometry is read where it is consistent: AppKit points on macOS, where
//! Tauri's physical coordinates overlap across displays of different scales,
//! and physical pixels elsewhere.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use super::tray_panel::Bounds;

/// Rust → every window, macOS only: a display was added, removed or
/// rearranged.
#[cfg(target_os = "macos")]
pub const SCREENS_EVENT: &str = "screens:changed";

/// What [`SCREENS_EVENT`] says: whether any display still has a notch.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, serde::Serialize)]
struct ScreensChanged {
    notch: bool,
}

/// How often the pointer is read while a follower is shown.
const POLL: Duration = Duration::from_millis(250);
/// How long the pointer stays on a new display before followers move, so
/// crossing a screen edge briefly doesn't drag them along.
const SETTLE: Duration = Duration::from_millis(300);
/// Gaps this close count as centred: seeded positions are rounded.
const CENTRED: f64 = 2.0;

/// What tells one display from another. On macOS it is the display's ID,
/// which holds while displays come, go and change places; elsewhere it is
/// the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScreenId {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Display(u32),
    Frame(Bounds),
}

/// A display: what identifies it, its frame, the part not under a menu
/// bar, dock or taskbar, and its scale (1 in AppKit points).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub id: ScreenId,
    pub frame: Bounds,
    pub visible: Bounds,
    pub scale: f64,
}

/// The display containing (`x`, `y`), or the nearest one when the point
/// falls in a gap between displays. `None` without displays.
pub fn display_containing(
    frames: impl IntoIterator<Item = Bounds>,
    x: f64,
    y: f64,
) -> Option<usize> {
    let distance = |b: &Bounds| {
        let dx = (b.x - x).max(x - b.right()).max(0.0);
        let dy = (b.y - y).max(y - b.bottom()).max(0.0);
        dx * dx + dy * dy
    };
    frames
        .into_iter()
        .enumerate()
        .map(|(i, b)| (if b.contains(x, y) { -1.0 } else { distance(&b) }, i))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i)| i)
}

/// One axis of [`carry`]: keeps the gap to the nearer edge, or the centre.
fn carry_axis(pos: f64, size: f64, from: (f64, f64), to: (f64, f64), ratio: f64) -> f64 {
    let before = pos - from.0;
    let after = from.0 + from.1 - (pos + size);
    let size = size * ratio;
    if (before - after).abs() <= CENTRED {
        to.0 + (to.1 - size) / 2.0
    } else if before < after {
        to.0 + before * ratio
    } else {
        to.0 + to.1 - size - after * ratio
    }
}

/// Where a `window` on `from` lands on `to`: on each axis it keeps its gap
/// to the frame edge it sits nearer, or stays centred, scaled to the new
/// display's density. A window clear of the old display's menu bar, dock or
/// taskbar is kept clear of the new one's; any window stays on screen.
pub fn carry(window: Bounds, from: Screen, to: Screen) -> (f64, f64) {
    let ratio = to.scale / from.scale;
    let x = carry_axis(
        window.x,
        window.width,
        (from.frame.x, from.frame.width),
        (to.frame.x, to.frame.width),
        ratio,
    );
    let y = carry_axis(
        window.y,
        window.height,
        (from.frame.y, from.frame.height),
        (to.frame.y, to.frame.height),
        ratio,
    );
    let visible = from.visible;
    let clear = window.x >= visible.x
        && window.y >= visible.y
        && window.right() <= visible.right()
        && window.bottom() <= visible.bottom();
    let area = if clear { to.visible } else { to.frame };
    let (width, height) = (window.width * ratio, window.height * ratio);
    (
        x.min(area.right() - width).max(area.x),
        y.min(area.bottom() - height).max(area.y),
    )
}

/// Reports a value once it has held, unchanged, for [`SETTLE`], and again
/// each time a new one holds. The first value counts too: the pointer may
/// have left a display between a show and the first reading.
#[derive(Debug)]
pub struct Settle<T> {
    current: Option<T>,
    pending: Option<(T, Instant)>,
}

impl<T> Default for Settle<T> {
    fn default() -> Self {
        Self {
            current: None,
            pending: None,
        }
    }
}

impl<T: Copy + PartialEq> Settle<T> {
    pub fn observe(&mut self, value: T, now: Instant) -> Option<T> {
        if self.current == Some(value) {
            self.pending = None;
            return None;
        }
        match self.pending {
            Some((pending, since)) if pending == value => {
                if now.duration_since(since) < SETTLE {
                    return None;
                }
                self.current = Some(value);
                self.pending = None;
                Some(value)
            }
            _ => {
                self.pending = Some((value, now));
                None
            }
        }
    }
}

/// What showed the user on a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Pointer,
    Focus,
}

/// What a reading knows of the focused window. A plain read counts as a
/// move only when the window is on a new display; a read after an app
/// switch counts as one even onto the same display, since the switch is
/// newer than wherever the pointer went unseen. An app that comes to the
/// front with no window on screen leaves the pointer to decide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Focus<W> {
    Unread,
    Read(W),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Switched(W),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Windowless,
}

impl<W> Focus<W> {
    fn map<V>(self, f: impl FnOnce(W) -> V) -> Focus<V> {
        match self {
            Self::Unread => Focus::Unread,
            Self::Read(w) => Focus::Read(f(w)),
            Self::Switched(w) => Focus::Switched(f(w)),
            Self::Windowless => Focus::Windowless,
        }
    }
}

/// The display each signal last showed the user on, and when it moved
/// there. The user works on the display the later of the two moved to: the
/// pointer's after a mouse move, the focused window's after an app or Space
/// switch from the keyboard. Equal times go to focus.
#[derive(Debug)]
pub struct Recency<T> {
    pointer: Option<(T, Instant)>,
    focus: Option<(T, Instant)>,
}

impl<T> Default for Recency<T> {
    fn default() -> Self {
        Self {
            pointer: None,
            focus: None,
        }
    }
}

impl<T: Copy + PartialEq> Recency<T> {
    /// Records where each signal is now. The pointer's time changes only
    /// when its display does.
    pub fn observe(&mut self, pointer: T, focus: Focus<T>, now: Instant) {
        let moved = |slot: &Option<(T, Instant)>, value| slot.is_none_or(|(last, _)| last != value);
        if moved(&self.pointer, pointer) {
            self.pointer = Some((pointer, now));
        }
        match focus {
            Focus::Read(value) if !moved(&self.focus, value) => {}
            Focus::Read(value) | Focus::Switched(value) => self.focus = Some((value, now)),
            Focus::Windowless => self.focus = None,
            Focus::Unread => {}
        }
    }

    /// Forgets the focused window's display unless `present` still has it,
    /// so a display unplugged and plugged back in can't bring stale focus
    /// back with it.
    pub fn forget_focus_unless(&mut self, present: impl Fn(T) -> bool) {
        if self.focus.is_some_and(|(focus, _)| !present(focus)) {
            self.focus = None;
        }
    }

    /// The display the user works on, and the signal that put them there.
    pub fn active(&self) -> Option<(T, Signal)> {
        match (self.pointer, self.focus) {
            (Some((pointer, at)), Some((_, since))) if at > since => {
                Some((pointer, Signal::Pointer))
            }
            (_, Some((focus, _))) => Some((focus, Signal::Focus)),
            (Some((pointer, _)), None) => Some((pointer, Signal::Pointer)),
            (None, None) => None,
        }
    }
}

/// Where the user is on displays, as [`Recency`] keeps it.
#[derive(Default)]
pub struct ActiveDisplay(Mutex<Recency<ScreenId>>);

/// Records a reading of the pointer and the focused window's frame, and
/// returns the index of the display the user works on: the pointer's when
/// the display the record names is gone.
pub fn active_display(
    recency: &mut Recency<ScreenId>,
    screens: &[Screen],
    cursor: (f64, f64),
    focus: Focus<Bounds>,
    now: Instant,
) -> Option<usize> {
    let locate = |(x, y): (f64, f64)| display_containing(screens.iter().map(|s| s.frame), x, y);
    let pointer = locate(cursor)?;
    recency.forget_focus_unless(|id| screens.iter().any(|s| s.id == id));
    // A window across two displays counts where its centre is.
    let focus =
        focus.map(|window| locate(window.center()).map_or(screens[pointer].id, |i| screens[i].id));
    recency.observe(screens[pointer].id, focus, now);
    recency
        .active()
        .and_then(|(id, _)| screens.iter().position(|s| s.id == id))
        .or(Some(pointer))
}

/// The frontmost app's window as a plain read: no window says nothing.
/// Main thread only.
pub fn focus_now() -> Focus<Bounds> {
    focused_window(None).map_or(Focus::Unread, Focus::Read)
}

/// Every display, the pointer, and the display the user works on, after
/// recording this reading with `focus`. The follow watch passes
/// [`Focus::Unread`] and leaves focus to app and Space switches, which
/// report it. Main thread on macOS.
pub fn read_active(
    app: &AppHandle,
    focus: Focus<Bounds>,
) -> Option<(Vec<Screen>, (f64, f64), Screen)> {
    let (screens, cursor) = read(app)?;
    let state = app.state::<ActiveDisplay>();
    let mut recency = state.0.lock().unwrap_or_else(PoisonError::into_inner);
    let before = recency.active().map(|(id, _)| id);
    let index = active_display(&mut recency, &screens, cursor, focus, Instant::now())?;
    let after = recency.active();
    drop(recency);
    if let Some((id, by)) = after.filter(|(id, _)| before != Some(*id)) {
        tracing::debug!(display = ?id, ?by, "the user moved to another display");
    }
    let active = screens[index];
    Some((screens, cursor, active))
}

/// A surface that follows the user between displays while shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follower {
    Ambient,
    Insight,
}

impl Follower {
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "insight" => Some(Self::Insight),
            _ => None,
        }
    }
}

#[derive(Default)]
struct FollowState {
    shown: Vec<Follower>,
    polling: bool,
    settle: Settle<ScreenId>,
}

/// The shown followers and the follow watch that runs while there are any.
#[derive(Default)]
pub struct Following(Mutex<FollowState>);

/// Records whether `follower` is shown, and starts the follow watch, which
/// tracks the active display, when the first follower shows. The watch ends by itself once none is.
pub fn set_following(app: &AppHandle, follower: Follower, shown: bool) {
    let state = app.state::<Following>();
    let Ok(mut s) = state.0.lock() else {
        return;
    };
    s.shown.retain(|f| *f != follower);
    if shown {
        s.shown.push(follower);
    }
    if s.shown.is_empty() || s.polling {
        return;
    }
    s.settle = Settle::default();
    let handle = app.clone();
    s.polling = std::thread::Builder::new()
        .name("follow-display".into())
        .spawn(move || watch(handle))
        .is_ok();
}

fn watch(app: AppHandle) {
    loop {
        std::thread::sleep(POLL);
        {
            let state = app.state::<Following>();
            let Ok(mut s) = state.0.lock() else {
                return;
            };
            if s.shown.is_empty() {
                s.polling = false;
                return;
            }
        }
        // AppKit's screens are read on the main thread.
        #[cfg(target_os = "macos")]
        {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || tick(&handle));
        }
        #[cfg(not(target_os = "macos"))]
        tick(&app);
    }
}

/// Moves the shown followers once the user has settled on a new display.
fn tick(app: &AppHandle) {
    let Some((screens, cursor, to)) = read_active(app, Focus::Unread) else {
        return;
    };
    let shown = {
        let state = app.state::<Following>();
        let Ok(mut s) = state.0.lock() else {
            return;
        };
        if s.settle.observe(to.id, Instant::now()).is_none() {
            return;
        }
        s.shown.clone()
    };
    tracing::debug!(display = ?to.id, followers = ?shown, "followers settle on a display");
    for follower in shown {
        match follower {
            Follower::Ambient => super::ambient::follow(app, to.id),
            Follower::Insight => carry_window(app, "insight", &screens, to, cursor),
        }
    }
}

/// Watches for displays being added, removed or rearranged. Each change
/// tells every window whether a notch is left and refits the ambient
/// surface. Runs once from the setup hook, on the main thread.
#[cfg(target_os = "macos")]
pub fn watch_screens(app: &AppHandle) {
    use block2::RcBlock;
    use std::ptr::NonNull;
    use tauri::Emitter;
    use tauri_nspanel::objc2_app_kit::NSApplicationDidChangeScreenParametersNotification;
    use tauri_nspanel::objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};
    let handle = app.clone();
    let changed = RcBlock::new(move |_: NonNull<NSNotification>| {
        let notch = super::ambient::any_notch();
        let _ = handle.emit(SCREENS_EVENT, ScreensChanged { notch });
        super::ambient::refit(&handle);
    });
    // SAFETY: the block runs on the main queue, where AppKit is read.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationDidChangeScreenParametersNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &changed,
        )
    };
    // The observer lives as long as the app.
    std::mem::forget(observer);
}

/// How long after an app switch that found no window to look once more:
/// a switch to another Space or a full-screen app announces the app before
/// its window is on screen.
#[cfg(target_os = "macos")]
const SWITCH_RETRY: Duration = Duration::from_millis(150);

/// Records which display the frontmost app's window is on each time the
/// user switches apps or Spaces, so a keyboard switch moves them as a mouse
/// move does. An app switch always counts; a Space switch counts only if it
/// leaves the focused window on another display, since swiping an empty
/// Space keeps the app in front. Reads window frames only, which needs no
/// permission. Runs once from the setup hook, on the main thread.
#[cfg(target_os = "macos")]
pub fn watch_focus(app: &AppHandle) {
    use block2::RcBlock;
    use std::ptr::NonNull;
    use tauri_nspanel::objc2_app_kit::{
        NSRunningApplication, NSWorkspace, NSWorkspaceActiveSpaceDidChangeNotification,
        NSWorkspaceApplicationKey, NSWorkspaceDidActivateApplicationNotification,
    };
    use tauri_nspanel::objc2_foundation::{NSNotification, NSOperationQueue};
    let handle = app.clone();
    let activated = RcBlock::new(move |note: NonNull<NSNotification>| {
        // SAFETY: AppKit hands the block a live notification, and its key
        // is an immutable static.
        let pid = unsafe { note.as_ref() }
            .userInfo()
            .and_then(|info| info.objectForKey(unsafe { NSWorkspaceApplicationKey }))
            .and_then(|app| app.downcast::<NSRunningApplication>().ok())
            .map(|app| app.processIdentifier());
        if let Some(window) = focused_window(pid) {
            read_active(&handle, Focus::Switched(window));
            return;
        }
        // The window may not be on screen yet. A follow watch never reads
        // focus, so wait once here rather than for the next show.
        read_active(&handle, Focus::Windowless);
        let retry = handle.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SWITCH_RETRY);
            let main = retry.clone();
            let _ = main.run_on_main_thread(move || {
                if let Some(window) = focused_window(pid) {
                    read_active(&retry, Focus::Switched(window));
                }
            });
        });
    });
    let handle = app.clone();
    let space = RcBlock::new(move |_: NonNull<NSNotification>| {
        read_active(&handle, focus_now());
    });
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: AppKit's notification names are immutable statics.
    let observers = unsafe {
        [
            (NSWorkspaceDidActivateApplicationNotification, &activated),
            (NSWorkspaceActiveSpaceDidChangeNotification, &space),
        ]
    };
    for (name, block) in observers {
        // SAFETY: the block runs on the main queue, where AppKit is read.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                Some(&NSOperationQueue::mainQueue()),
                block,
            )
        };
        // The observer lives as long as the app.
        std::mem::forget(observer);
    }
}

/// Moves the overlay `label` onto the display the user works on, keeping
/// its place relative to the display's edges. Called on the main thread on
/// macOS, before the overlay shows.
pub fn carry_to_active(app: &AppHandle, label: &str) {
    if let Some((screens, cursor, to)) = read_active(app, focus_now()) {
        carry_window(app, label, &screens, to, cursor);
    }
}

/// Moves the window `label` onto `to`, unless it is already there or the
/// pointer is on it (hovering it or dragging it).
fn carry_window(app: &AppHandle, label: &str, screens: &[Screen], to: Screen, cursor: (f64, f64)) {
    let Some(window) = window_bounds(app, label) else {
        return;
    };
    if window.contains(cursor.0, cursor.1) {
        return;
    }
    let (cx, cy) = window.center();
    let Some(from) =
        display_containing(screens.iter().map(|s| s.frame), cx, cy).map(|i| screens[i])
    else {
        return;
    };
    if from.frame == to.frame {
        return;
    }
    let (x, y) = carry(window, from, to);
    move_window(app, label, x, y);
}

/// An AppKit rect (bottom-left origin, global points) as [`Bounds`]. The
/// carry rules are symmetric, so the flipped axis needs no conversion.
#[cfg(target_os = "macos")]
pub fn appkit_bounds(rect: tauri_nspanel::objc2_foundation::NSRect) -> Bounds {
    Bounds {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

/// A screen's display ID, from its `NSScreenNumber`; its frame if AppKit
/// gives none.
#[cfg(target_os = "macos")]
pub fn screen_id(screen: &tauri_nspanel::objc2_app_kit::NSScreen) -> ScreenId {
    use tauri_nspanel::objc2_foundation::{NSNumber, NSString};
    screen
        .deviceDescription()
        .objectForKey(&NSString::from_str("NSScreenNumber"))
        .and_then(|number| number.downcast::<NSNumber>().ok())
        .map_or(ScreenId::Frame(appkit_bounds(screen.frame())), |number| {
            ScreenId::Display(number.unsignedIntValue())
        })
}

#[cfg(target_os = "macos")]
pub fn read(_: &AppHandle) -> Option<(Vec<Screen>, (f64, f64))> {
    use tauri_nspanel::objc2_app_kit::{NSEvent, NSScreen};
    use tauri_nspanel::objc2_foundation::MainThreadMarker;
    let mtm = MainThreadMarker::new()?;
    let screens = NSScreen::screens(mtm)
        .iter()
        .map(|screen| Screen {
            id: screen_id(&screen),
            frame: appkit_bounds(screen.frame()),
            visible: appkit_bounds(screen.visibleFrame()),
            scale: 1.0,
        })
        .collect();
    let mouse = NSEvent::mouseLocation();
    Some((screens, (mouse.x, mouse.y)))
}

/// A window frame from the window server (top-left origin at the top of the
/// main display) in AppKit points (bottom-left origin), given the main
/// display's height.
#[cfg(any(target_os = "macos", test))]
pub fn flip(window: Bounds, main_height: f64) -> Bounds {
    Bounds {
        y: main_height - window.y - window.height,
        ..window
    }
}

/// Windows smaller than this on either side are helpers, not where the
/// user works.
#[cfg(any(target_os = "macos", test))]
const MIN_WINDOW: f64 = 50.0;

/// One on-screen window as the window server lists it.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy)]
pub struct WindowInfo {
    pub owner: i32,
    pub layer: i64,
    pub alpha: f64,
    pub bounds: Bounds,
}

/// The frame of `owner`'s front window among `windows`, listed front to
/// back: an ordinary window (layer 0), visible, and big enough to work in.
#[cfg(any(target_os = "macos", test))]
pub fn front_window(windows: impl IntoIterator<Item = WindowInfo>, owner: i32) -> Option<Bounds> {
    windows
        .into_iter()
        .find(|w| {
            w.owner == owner
                && w.layer == 0
                && w.alpha > 0.0
                && w.bounds.width >= MIN_WINDOW
                && w.bounds.height >= MIN_WINDOW
        })
        .map(|w| w.bounds)
}

/// The frame of the front window of the app `pid`, or of the frontmost app
/// without one, in AppKit points; `None` when that app shows no window, as
/// on the bare desktop. Window frames and owners need no permission; only
/// titles would. Main thread only.
#[cfg(target_os = "macos")]
fn focused_window(pid: Option<i32>) -> Option<Bounds> {
    use tauri_nspanel::objc2::rc::Retained;
    use tauri_nspanel::objc2::runtime::AnyObject;
    use tauri_nspanel::objc2_app_kit::{NSScreen, NSWorkspace};
    use tauri_nspanel::objc2_foundation::{
        MainThreadMarker, NSArray, NSDictionary, NSNumber, NSString,
    };
    type Info = NSDictionary<AnyObject, AnyObject>;
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *mut NSArray<Info>;
    }
    const ON_SCREEN_ONLY: u32 = 1 << 0;
    const EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
    let mtm = MainThreadMarker::new()?;
    let main_height = NSScreen::screens(mtm).firstObject()?.frame().size.height;
    let pid = match pid {
        Some(pid) => pid,
        None => NSWorkspace::sharedWorkspace()
            .frontmostApplication()?
            .processIdentifier(),
    };
    // SAFETY: a Copy function, so the caller owns the CFArray of
    // CFDictionary it returns, toll-free bridged to these types.
    let windows = unsafe {
        Retained::from_raw(CGWindowListCopyWindowInfo(
            ON_SCREEN_ONLY | EXCLUDE_DESKTOP_ELEMENTS,
            0,
        ))
    }?;
    let number = |info: &Info, key: &str| {
        info.objectForKey(&NSString::from_str(key))
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .map(|value| value.doubleValue())
    };
    let listed = windows.iter().filter_map(|info| {
        let bounds = info
            .objectForKey(&NSString::from_str("kCGWindowBounds"))?
            .downcast::<Info>()
            .ok()?;
        Some(WindowInfo {
            owner: number(&info, "kCGWindowOwnerPID")? as i32,
            layer: number(&info, "kCGWindowLayer")? as i64,
            alpha: number(&info, "kCGWindowAlpha").unwrap_or(1.0),
            bounds: Bounds {
                x: number(&bounds, "X")?,
                y: number(&bounds, "Y")?,
                width: number(&bounds, "Width")?,
                height: number(&bounds, "Height")?,
            },
        })
    });
    front_window(listed, pid).map(|frame| flip(frame, main_height))
}

/// Off macOS the focused window isn't read: the pointer alone says where
/// the user is.
#[cfg(not(target_os = "macos"))]
fn focused_window(_: Option<i32>) -> Option<Bounds> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn read(app: &AppHandle) -> Option<(Vec<Screen>, (f64, f64))> {
    use tauri::{PhysicalPosition, PhysicalSize};
    let rect = |position: PhysicalPosition<i32>, size: PhysicalSize<u32>| Bounds {
        x: position.x.into(),
        y: position.y.into(),
        width: size.width.into(),
        height: size.height.into(),
    };
    let screens = app
        .available_monitors()
        .ok()?
        .iter()
        .map(|monitor| {
            let work = monitor.work_area();
            let frame = rect(*monitor.position(), *monitor.size());
            Screen {
                id: ScreenId::Frame(frame),
                frame,
                visible: rect(work.position, work.size),
                scale: monitor.scale_factor(),
            }
        })
        .collect();
    let cursor = app.cursor_position().ok()?;
    Some((screens, (cursor.x, cursor.y)))
}

#[cfg(target_os = "macos")]
fn window_bounds(app: &AppHandle, label: &str) -> Option<Bounds> {
    use tauri_nspanel::ManagerExt;
    let panel = app.get_webview_panel(label).ok()?;
    Some(appkit_bounds(panel.as_panel().frame()))
}

#[cfg(target_os = "macos")]
fn move_window(app: &AppHandle, label: &str, x: f64, y: f64) {
    use tauri_nspanel::objc2_foundation::NSPoint;
    use tauri_nspanel::ManagerExt;
    if let Ok(panel) = app.get_webview_panel(label) {
        panel.as_panel().setFrameOrigin(NSPoint::new(x, y));
    }
}

#[cfg(not(target_os = "macos"))]
fn window_bounds(app: &AppHandle, label: &str) -> Option<Bounds> {
    let window = app.get_webview_window(label)?;
    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    Some(Bounds {
        x: position.x.into(),
        y: position.y.into(),
        width: size.width.into(),
        height: size.height.into(),
    })
}

#[cfg(not(target_os = "macos"))]
fn move_window(app: &AppHandle, label: &str, x: f64, y: f64) {
    if let Some(window) = app.get_webview_window(label) {
        let _ = window.set_position(tauri::PhysicalPosition::new(
            x.round() as i32,
            y.round() as i32,
        ));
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

    // A 1512×982 laptop with a 2560×1440 display to its right, tops aligned.
    const LAPTOP: Bounds = Bounds {
        x: 0.0,
        y: 0.0,
        width: 1512.0,
        height: 982.0,
    };
    const EXTERNAL: Bounds = Bounds {
        x: 1512.0,
        y: 0.0,
        width: 2560.0,
        height: 1440.0,
    };

    #[test]
    fn picks_the_display_under_the_pointer() {
        let frames = [LAPTOP, EXTERNAL];
        assert_eq!(display_containing(frames, 700.0, 500.0), Some(0));
        assert_eq!(display_containing(frames, 1512.0, 10.0), Some(1));
        assert_eq!(display_containing(frames, 4000.0, 1400.0), Some(1));
        // A display left of the main one has negative coordinates.
        let left = bounds(-1920.0, 200.0, 1920.0, 1080.0);
        assert_eq!(display_containing([LAPTOP, left], -5.0, 900.0), Some(1));
    }

    #[test]
    fn a_pointer_between_displays_takes_the_nearest() {
        // Below the shorter laptop, beside the taller external display.
        assert_eq!(
            display_containing([LAPTOP, EXTERNAL], 1400.0, 1200.0),
            Some(1)
        );
        assert_eq!(
            display_containing([LAPTOP, EXTERNAL], 200.0, 990.0),
            Some(0)
        );
        assert_eq!(display_containing([], 0.0, 0.0), None);
    }

    /// A display whose visible frame is the whole frame.
    fn bare(frame: Bounds) -> Screen {
        Screen {
            id: ScreenId::Frame(frame),
            frame,
            visible: frame,
            scale: 1.0,
        }
    }

    #[test]
    fn carries_a_middle_right_indicator_to_the_middle_right() {
        // 56×120 at 12 pt from the right edge, centred vertically.
        let window = bounds(1512.0 - 56.0 - 12.0, (982.0 - 120.0) / 2.0, 56.0, 120.0);
        let to = Screen {
            visible: bounds(1512.0, 25.0, 2560.0, 1415.0),
            ..bare(EXTERNAL)
        };
        assert_eq!(
            carry(window, bare(LAPTOP), to),
            (1512.0 + 2560.0 - 56.0 - 12.0, (1440.0 - 120.0) / 2.0)
        );
    }

    #[test]
    fn carries_a_top_centre_overlay_to_the_top_centre() {
        let window = bounds((1512.0 - 480.0) / 2.0, 56.0, 480.0, 300.0);
        assert_eq!(
            carry(window, bare(LAPTOP), bare(EXTERNAL)),
            (1512.0 + (2560.0 - 480.0) / 2.0, 56.0)
        );
    }

    #[test]
    fn a_moved_window_keeps_its_gaps_to_the_nearer_edges() {
        // Dragged near the top-left corner.
        let window = bounds(40.0, 100.0, 56.0, 120.0);
        assert_eq!(carry(window, bare(LAPTOP), bare(EXTERNAL)), (1552.0, 100.0));
        // Dragged near the bottom-right corner.
        let window = bounds(1400.0, 800.0, 56.0, 120.0);
        assert_eq!(
            carry(window, bare(LAPTOP), bare(EXTERNAL)),
            (1512.0 + 2560.0 - 56.0 - 56.0, 1440.0 - 120.0 - 62.0)
        );
    }

    #[test]
    fn keeps_a_carried_window_clear_of_the_bars_it_was_clear_of() {
        // 30 pt down, under the laptop's 24 pt menu bar; the external
        // display's menu bar is 40 pt.
        let from = Screen {
            visible: bounds(0.0, 24.0, 1512.0, 958.0),
            ..bare(LAPTOP)
        };
        let to = Screen {
            visible: bounds(1512.0, 40.0, 2560.0, 1400.0),
            ..bare(EXTERNAL)
        };
        let window = bounds(40.0, 30.0, 56.0, 120.0);
        assert_eq!(carry(window, from, to), (1552.0, 40.0));
        // A window over the menu bar may sit over the next one too.
        let window = bounds(40.0, 4.0, 56.0, 120.0);
        assert_eq!(carry(window, from, to), (1552.0, 4.0));
    }

    #[test]
    fn keeps_a_carried_window_on_screen() {
        // Bigger than its new display: pinned top-left.
        let window = bounds(0.0, 0.0, 1512.0, 982.0);
        let small = bounds(5000.0, 0.0, 800.0, 600.0);
        assert_eq!(carry(window, bare(LAPTOP), bare(small)), (5000.0, 0.0));
    }

    #[test]
    fn scales_gaps_between_displays_of_different_density() {
        // 100% to 150%, physical pixels: a 12 px gap becomes 18 px and the
        // 56 px window 84 px.
        let from = bare(bounds(0.0, 0.0, 1920.0, 1080.0));
        let to = Screen {
            scale: 1.5,
            ..bare(bounds(1920.0, 0.0, 3840.0, 2160.0))
        };
        let window = bounds(1920.0 - 56.0 - 12.0, 480.0, 56.0, 120.0);
        let (x, y) = carry(window, from, to);
        assert_eq!(x, 1920.0 + 3840.0 - 84.0 - 18.0);
        assert_eq!(y, (2160.0 - 180.0) / 2.0);
    }

    #[test]
    fn settles_on_a_display_only_after_the_pointer_stays() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut settle = Settle::default();
        assert_eq!(settle.observe(LAPTOP, at(0)), None);
        assert_eq!(settle.observe(LAPTOP, at(300)), Some(LAPTOP));
        // Crossing onto the external display and back doesn't count.
        assert_eq!(settle.observe(EXTERNAL, at(500)), None);
        assert_eq!(settle.observe(LAPTOP, at(750)), None);
        assert_eq!(settle.observe(EXTERNAL, at(1000)), None);
        assert_eq!(settle.observe(EXTERNAL, at(1250)), None);
        assert_eq!(settle.observe(EXTERNAL, at(1300)), Some(EXTERNAL));
        assert_eq!(settle.observe(EXTERNAL, at(1550)), None);
        // Coming back is a move too.
        assert_eq!(settle.observe(LAPTOP, at(1800)), None);
        assert_eq!(settle.observe(LAPTOP, at(2100)), Some(LAPTOP));
    }

    const ON_LAPTOP: ScreenId = ScreenId::Display(1);
    const ON_EXTERNAL: ScreenId = ScreenId::Display(2);

    fn desk() -> [Screen; 2] {
        [
            Screen {
                id: ON_LAPTOP,
                ..bare(LAPTOP)
            },
            Screen {
                id: ON_EXTERNAL,
                ..bare(EXTERNAL)
            },
        ]
    }

    #[test]
    fn a_keyboard_app_switch_moves_the_user_without_the_pointer() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut recency = Recency::default();
        recency.observe(ON_LAPTOP, Focus::Read(ON_LAPTOP), at(0));
        // Cmd-Tab to an app whose window is on the external display; the
        // pointer stays on the laptop.
        recency.observe(ON_LAPTOP, Focus::Switched(ON_EXTERNAL), at(5_000));
        assert_eq!(recency.active(), Some((ON_EXTERNAL, Signal::Focus)));
        // Readings of the parked pointer don't take the user back.
        recency.observe(ON_LAPTOP, Focus::Unread, at(9_000));
        assert_eq!(recency.active(), Some((ON_EXTERNAL, Signal::Focus)));
    }

    #[test]
    fn a_mouse_move_after_a_switch_takes_the_user_along() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut recency = Recency::default();
        recency.observe(ON_LAPTOP, Focus::Switched(ON_EXTERNAL), at(0));
        recency.observe(ON_EXTERNAL, Focus::Unread, at(2_000));
        recency.observe(ON_LAPTOP, Focus::Unread, at(4_000));
        assert_eq!(recency.active(), Some((ON_LAPTOP, Signal::Pointer)));
    }

    #[test]
    fn a_switch_to_an_app_on_the_same_display_still_outranks_an_unseen_pointer_move() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut recency = Recency::default();
        recency.observe(ON_LAPTOP, Focus::Switched(ON_LAPTOP), at(0));
        // The pointer crossed to the external display unseen, then Cmd-Tab
        // brought another app on the laptop to the front.
        recency.observe(ON_EXTERNAL, Focus::Switched(ON_LAPTOP), at(3_000));
        assert_eq!(recency.active(), Some((ON_LAPTOP, Signal::Focus)));
        // A plain read finding the window where it was is no move: the
        // pointer, seen moving later, wins.
        recency.observe(ON_LAPTOP, Focus::Unread, at(4_000));
        recency.observe(ON_EXTERNAL, Focus::Read(ON_LAPTOP), at(6_000));
        assert_eq!(recency.active(), Some((ON_EXTERNAL, Signal::Pointer)));
    }

    #[test]
    fn a_focused_window_switched_within_an_app_counts_once_read() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut recency = Recency::default();
        recency.observe(ON_LAPTOP, Focus::Read(ON_LAPTOP), at(0));
        // Cmd-` to the app's window on the external display: no switch is
        // reported, but the next read finds the window moved.
        recency.observe(ON_LAPTOP, Focus::Read(ON_EXTERNAL), at(2_000));
        assert_eq!(recency.active(), Some((ON_EXTERNAL, Signal::Focus)));
    }

    #[test]
    fn without_a_focused_window_the_pointer_decides() {
        let mut recency = Recency::default();
        assert_eq!(recency.active(), None);
        recency.observe(ON_EXTERNAL, Focus::Unread, Instant::now());
        assert_eq!(recency.active(), Some((ON_EXTERNAL, Signal::Pointer)));
    }

    #[test]
    fn the_active_display_is_where_the_focused_window_sits() {
        let screens = desk();
        let mut recency = Recency::default();
        let start = Instant::now();
        let cursor = (700.0, 500.0);
        assert_eq!(
            active_display(&mut recency, &screens, cursor, Focus::Unread, start),
            Some(0)
        );
        // A window straddling both displays counts where its centre is.
        let window = bounds(1400.0, 100.0, 800.0, 600.0);
        let later = start + Duration::from_secs(1);
        assert_eq!(
            active_display(
                &mut recency,
                &screens,
                cursor,
                Focus::Switched(window),
                later
            ),
            Some(1)
        );
    }

    #[test]
    fn a_focused_window_on_a_display_now_gone_leaves_it_to_the_pointer() {
        let screens = desk();
        let mut recency = Recency::default();
        let start = Instant::now();
        let window = bounds(2000.0, 100.0, 800.0, 600.0);
        let cursor = (700.0, 500.0);
        active_display(
            &mut recency,
            &screens,
            cursor,
            Focus::Switched(window),
            start,
        );
        // The external display is unplugged; the laptop is all that's left.
        let later = start + Duration::from_secs(1);
        assert_eq!(
            active_display(&mut recency, &screens[..1], cursor, Focus::Unread, later),
            Some(0)
        );
    }

    #[test]
    fn a_switch_whose_window_shows_late_counts_once_the_retry_finds_it() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut recency = Recency::default();
        recency.observe(ON_LAPTOP, Focus::Switched(ON_LAPTOP), at(0));
        // Cmd-Tab to a full-screen app on the external display: the switch
        // arrives before its window is listed, then the retry finds it.
        recency.observe(ON_LAPTOP, Focus::Windowless, at(4_000));
        recency.observe(ON_LAPTOP, Focus::Switched(ON_EXTERNAL), at(4_150));
        assert_eq!(recency.active(), Some((ON_EXTERNAL, Signal::Focus)));
    }

    #[test]
    fn a_switch_to_an_app_without_windows_leaves_it_to_the_pointer() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut recency = Recency::default();
        recency.observe(ON_LAPTOP, Focus::Switched(ON_EXTERNAL), at(1_000));
        assert_eq!(recency.active(), Some((ON_EXTERNAL, Signal::Focus)));
        // Finder with no windows comes to the front; the pointer sat on the
        // laptop all along, so the stale focus can't outrank it.
        recency.observe(ON_LAPTOP, Focus::Windowless, at(2_000));
        assert_eq!(recency.active(), Some((ON_LAPTOP, Signal::Pointer)));
    }

    #[test]
    fn helper_and_transparent_windows_do_not_decide_the_display() {
        let window = |owner, layer, alpha, bounds| WindowInfo {
            owner,
            layer,
            alpha,
            bounds,
        };
        let main = bounds(1800.0, 100.0, 1200.0, 800.0);
        let listed = [
            window(7, 0, 1.0, bounds(0.0, 0.0, 900.0, 600.0)),
            window(42, 25, 1.0, bounds(10.0, 0.0, 300.0, 24.0)),
            window(42, 0, 0.0, bounds(0.0, 0.0, 1512.0, 982.0)),
            window(42, 0, 1.0, bounds(700.0, 500.0, 40.0, 40.0)),
            window(42, 0, 1.0, main),
        ];
        assert_eq!(front_window(listed, 42), Some(main));
        assert_eq!(front_window(listed, 99), None);
    }

    #[test]
    fn focus_on_an_unplugged_display_does_not_come_back_with_it() {
        let [laptop, external] = desk();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut recency = Recency::default();
        let cursor = (700.0, 500.0);
        let window = bounds(2000.0, 100.0, 800.0, 600.0);
        let both = [laptop, external];
        active_display(&mut recency, &both, cursor, Focus::Switched(window), at(0));
        assert_eq!(recency.active(), Some((ON_EXTERNAL, Signal::Focus)));
        // Unplugged: the record of it goes.
        active_display(&mut recency, &[laptop], cursor, Focus::Unread, at(1_000));
        // Plugged back in, the user is still on the laptop.
        assert_eq!(
            active_display(&mut recency, &both, cursor, Focus::Unread, at(2_000)),
            Some(0)
        );
    }

    #[test]
    fn flips_window_server_frames_into_appkit_points() {
        // 100 pt tall, 50 pt below the top of a 982 pt main display.
        let window = bounds(10.0, 50.0, 300.0, 100.0);
        assert_eq!(flip(window, 982.0), bounds(10.0, 832.0, 300.0, 100.0));
        // A display above the main one has negative window-server y.
        let above = bounds(0.0, -1000.0, 300.0, 100.0);
        assert_eq!(flip(above, 982.0).y, 1882.0);
    }
}
