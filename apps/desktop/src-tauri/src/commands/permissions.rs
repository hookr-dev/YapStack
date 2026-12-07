//! OS permission checks and privacy-settings deep links.
//!
//! On macOS 14.2+ the Core Audio process tap used by cpal's system audio
//! loopback is gated by the Screen Recording TCC permission. Mic permission
//! is triggered lazily by cpal the first time a mic stream is opened. Paste
//! drives System Events through osascript, which needs both Accessibility
//! and Automation. Every `check_*` here reads status without prompting.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::commands::audio::{AudioManagerState, PermissionStatusDto};
use crate::commands::error::CommandError;

#[derive(Debug, Clone, Copy, Serialize, Type)]
pub enum ScreenCapturePermissionDto {
    // Granted/NotDetermined are only constructed on macOS (the inverse of
    // Unavailable below), so off macOS rustc sees them as never built.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Granted,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NotDetermined,
    // Only returned on non-macOS where Screen Recording TCC doesn't exist; the
    // target_os cfg means rustc can't see this variant constructed on macOS.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Unavailable,
}

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[cfg(target_os = "macos")]
fn preflight() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

#[cfg(target_os = "macos")]
fn request() {
    unsafe {
        let _ = CGRequestScreenCaptureAccess();
    }
}

#[tauri::command]
#[specta::specta]
pub async fn check_screen_capture_permission() -> Result<ScreenCapturePermissionDto, CommandError> {
    #[cfg(target_os = "macos")]
    let result = if preflight() {
        ScreenCapturePermissionDto::Granted
    } else {
        ScreenCapturePermissionDto::NotDetermined
    };
    #[cfg(not(target_os = "macos"))]
    let result = ScreenCapturePermissionDto::Unavailable;
    Ok(result)
}

/// Triggers the Screen Recording TCC prompt if the app has never asked. The
/// OS dialog is shown asynchronously, so callers should re-check via
/// `check_screen_capture_permission` after the user has responded.
#[tauri::command]
#[specta::specta]
pub async fn request_screen_capture_permission() -> Result<ScreenCapturePermissionDto, CommandError>
{
    #[cfg(target_os = "macos")]
    let result = if preflight() {
        ScreenCapturePermissionDto::Granted
    } else {
        request();
        ScreenCapturePermissionDto::NotDetermined
    };
    #[cfg(not(target_os = "macos"))]
    let result = ScreenCapturePermissionDto::Unavailable;
    Ok(result)
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    #[link(name = "AVFoundation", kind = "framework")]
    extern "C" {
        static AVMediaTypeAudio: *const c_void;
    }

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const std::ffi::c_char) -> *mut c_void;
        fn sel_registerName(name: *const std::ffi::c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
    }

    #[repr(C)]
    struct AEDesc {
        descriptor_type: u32,
        data_handle: *mut c_void,
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn AECreateDesc(
            type_code: u32,
            data: *const c_void,
            size: isize,
            result: *mut AEDesc,
        ) -> i16;
        fn AEDisposeDesc(desc: *mut AEDesc) -> i16;
        fn AEDeterminePermissionToAutomateTarget(
            target: *const AEDesc,
            event_class: u32,
            event_id: u32,
            ask_user_if_needed: u8,
        ) -> i32;
    }

    /// `AVAuthorizationStatus` for audio capture: 0 not determined,
    /// 1 restricted, 2 denied, 3 authorized.
    pub fn microphone_status() -> isize {
        type Msg = unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> isize;
        // SAFETY: objc_msgSend is called through the exact signature of
        // +[AVCaptureDevice authorizationStatusForMediaType:], which takes one
        // NSString and returns an NSInteger.
        unsafe {
            let class = objc_getClass(c"AVCaptureDevice".as_ptr());
            let sel = sel_registerName(c"authorizationStatusForMediaType:".as_ptr());
            let send: Msg = std::mem::transmute(objc_msgSend as *const ());
            send(class, sel, AVMediaTypeAudio)
        }
    }

    pub fn accessibility_trusted() -> bool {
        unsafe { AXIsProcessTrusted() != 0 }
    }

    const fn four_cc(code: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*code)
    }

    /// `AEDeterminePermissionToAutomateTarget` for System Events, without
    /// asking: 0 allowed, -1743 denied, -1744 not yet asked, -600 System
    /// Events isn't running.
    pub fn automation_status() -> i32 {
        let bundle = b"com.apple.systemevents";
        let mut target = AEDesc {
            descriptor_type: 0,
            data_handle: std::ptr::null_mut(),
        };
        // SAFETY: `target` is initialised by AECreateDesc before use and
        // disposed exactly once.
        unsafe {
            if AECreateDesc(
                four_cc(b"bund"),
                bundle.as_ptr().cast(),
                bundle.len() as isize,
                &mut target,
            ) != 0
            {
                return -1;
            }
            let wildcard = four_cc(b"****");
            let status = AEDeterminePermissionToAutomateTarget(&target, wildcard, wildcard, 0);
            AEDisposeDesc(&mut target);
            status
        }
    }
}

/// Capture failed because of the Windows microphone privacy switch: WASAPI
/// reports `E_ACCESSDENIED`. Tested on every platform, called only on Windows.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn is_windows_mic_privacy_denial(capture_error: &str) -> bool {
    capture_error.contains("0x80070005")
        || capture_error
            .to_ascii_lowercase()
            .contains("access is denied")
}

/// macOS reads the mic's authorization directly. Windows has no
/// non-prompting check, so it reports from the last capture error.
#[tauri::command]
#[specta::specta]
pub async fn check_microphone_permission(
    state: tauri::State<'_, AudioManagerState>,
) -> Result<PermissionStatusDto, CommandError> {
    #[cfg(target_os = "macos")]
    let result = {
        let _ = state;
        match macos::microphone_status() {
            3 => PermissionStatusDto::Granted,
            0 => PermissionStatusDto::NotDetermined,
            _ => PermissionStatusDto::Denied,
        }
    };
    #[cfg(target_os = "windows")]
    let result = {
        let status = state.lock().await.status();
        if status
            .error_message
            .as_deref()
            .is_some_and(is_windows_mic_privacy_denial)
        {
            PermissionStatusDto::Denied
        } else if status.mic_active {
            PermissionStatusDto::Granted
        } else {
            PermissionStatusDto::NotDetermined
        }
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let result = {
        let _ = state;
        PermissionStatusDto::Unavailable
    };
    Ok(result)
}

/// Whether macOS lets YapStack send keystrokes. The OS reports only trusted
/// or not, so "not trusted" is `NotDetermined`.
#[tauri::command]
#[specta::specta]
pub async fn check_accessibility_permission() -> Result<PermissionStatusDto, CommandError> {
    #[cfg(target_os = "macos")]
    let result = if macos::accessibility_trusted() {
        PermissionStatusDto::Granted
    } else {
        PermissionStatusDto::NotDetermined
    };
    #[cfg(not(target_os = "macos"))]
    let result = PermissionStatusDto::Unavailable;
    Ok(result)
}

/// Whether macOS lets YapStack drive System Events, which paste goes
/// through. Never prompts; the first paste does.
#[tauri::command]
#[specta::specta]
pub async fn check_automation_permission() -> Result<PermissionStatusDto, CommandError> {
    #[cfg(target_os = "macos")]
    let result = match tokio::task::spawn_blocking(macos::automation_status)
        .await
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })? {
        0 => PermissionStatusDto::Granted,
        -1743 => PermissionStatusDto::Denied,
        _ => PermissionStatusDto::NotDetermined,
    };
    #[cfg(not(target_os = "macos"))]
    let result = PermissionStatusDto::Unavailable;
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
pub enum PrivacyPane {
    Microphone,
    ScreenRecording,
    Accessibility,
    Automation,
}

/// The settings page that controls `pane` on this platform, if it has one.
pub fn privacy_settings_url(pane: PrivacyPane) -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some(match pane {
            PrivacyPane::Microphone => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            PrivacyPane::ScreenRecording => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            PrivacyPane::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            PrivacyPane::Automation => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation"
            }
        })
    } else if cfg!(target_os = "windows") && pane == PrivacyPane::Microphone {
        Some("ms-settings:privacy-microphone")
    } else {
        None
    }
}

#[tauri::command]
#[specta::specta]
pub async fn open_privacy_settings(pane: PrivacyPane) -> Result<(), CommandError> {
    let url = privacy_settings_url(pane).ok_or_else(|| CommandError::InvalidInput {
        message: format!("{pane:?} has no settings page on this platform"),
    })?;
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| CommandError::Internal {
        message: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_privacy_denial_is_recognized_by_its_hresult_or_message() {
        assert!(is_windows_mic_privacy_denial(
            "failed to build audio stream: Access is denied. (0x80070005)"
        ));
        assert!(is_windows_mic_privacy_denial("E_ACCESSDENIED: 0x80070005"));
        assert!(!is_windows_mic_privacy_denial(
            "failed to build audio stream: The device is in use"
        ));
        assert!(!is_windows_mic_privacy_denial("device not found: USB Mic"));
    }

    #[test]
    fn each_pane_links_where_the_platform_has_a_page() {
        for pane in [
            PrivacyPane::Microphone,
            PrivacyPane::ScreenRecording,
            PrivacyPane::Accessibility,
            PrivacyPane::Automation,
        ] {
            let url = privacy_settings_url(pane);
            if cfg!(target_os = "macos") {
                assert!(url.unwrap().starts_with(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_"
                ));
            } else if cfg!(target_os = "windows") {
                assert_eq!(url.is_some(), pane == PrivacyPane::Microphone);
            } else {
                assert!(url.is_none());
            }
        }
    }

    /// The FFI calls answer without prompting or crashing on a real Mac.
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_checks_read_status_through_the_os() {
        assert!((0..=3).contains(&macos::microphone_status()));
        let _ = macos::accessibility_trusted();
        assert!([0, -600, -1743, -1744].contains(&macos::automation_status()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_panes_name_the_exact_privacy_list() {
        assert!(privacy_settings_url(PrivacyPane::Microphone)
            .unwrap()
            .ends_with("?Privacy_Microphone"));
        assert!(privacy_settings_url(PrivacyPane::ScreenRecording)
            .unwrap()
            .ends_with("?Privacy_ScreenCapture"));
        assert!(privacy_settings_url(PrivacyPane::Accessibility)
            .unwrap()
            .ends_with("?Privacy_Accessibility"));
        assert!(privacy_settings_url(PrivacyPane::Automation)
            .unwrap()
            .ends_with("?Privacy_Automation"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_mic_links_to_its_privacy_page() {
        assert_eq!(
            privacy_settings_url(PrivacyPane::Microphone),
            Some("ms-settings:privacy-microphone")
        );
    }
}
