//! In its own test binary because the mock app links Tauri's dialogs, which on
//! Windows need the common-controls manifest `build.rs` gives integration tests.

use tauri::Manager;

/// `yapstack-mcp` finds the app's files with its own resolver. A Tauri
/// upgrade that moved `app_config_dir()` would split them (ADR 0009).
#[test]
fn agent_server_resolves_the_app_config_dir_tauri_does() {
    let app = tauri::test::mock_builder()
        .build(tauri::generate_context!(test = true))
        .expect("mock app");
    assert_eq!(
        app.path().app_config_dir().ok(),
        yapstack_library::paths::app_config_dir()
    );
}
