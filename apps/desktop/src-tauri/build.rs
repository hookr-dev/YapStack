fn main() {
    manifest_for_integration_tests();
    tauri_build::build()
}

/// tauri-build gives the app the common-controls v6 manifest but not test
/// binaries. Without it, a Windows test that links Tauri's dialogs fails to
/// start with STATUS_ENTRYPOINT_NOT_FOUND.
fn manifest_for_integration_tests() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-tests=/MANIFESTDEPENDENCY:type='win32' \
         name='Microsoft.Windows.Common-Controls' version='6.0.0.0' \
         processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
    );
}
