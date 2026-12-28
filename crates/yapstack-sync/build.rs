// SPDX-License-Identifier: AGPL-3.0-only
//! Static-link the pinned cr-sqlite v0.16.3 CRR engine INTO this crate (R6).
//!
//! There is no published `crsqlite` Rust crate; upstream ships a loadable
//! extension whose Rust half is a `#![no_std]` `staticlib` requiring the pinned
//! `nightly-2023-10-05` toolchain. We therefore:
//!
//!   1. Build the vendored Rust bundle (`crsql_bundle_static`) STANDALONE with the
//!      pinned nightly (its own `rust-toolchain.toml`) into `OUT_DIR`, producing
//!      `libcrsql_bundle_static.a` on unix (macOS/linux/iOS) or `crsql_bundle_static.lib`
//!      on windows-msvc, for the target this crate is built for. It is excluded from
//!      this workspace's stable graph (root `Cargo.toml` `exclude`), so it never
//!      contaminates the build.
//!   2. Compile the three vendored C shims (`crsqlite.c`, `changes-vtab.c`,
//!      `ext-data.c`) with `-DSQLITE_CORE` so they bind DIRECTLY to the SQLite
//!      symbols that `rusqlite`'s bundled `libsqlite3-sys` exports (NOT the
//!      loadable-extension API — the desktop stack disables `load_extension`).
//!   3. Link both into `yapstack-sync`. Registration at runtime is via
//!      `sqlite3_auto_extension(sqlite3_crsqlite_init)` (see `crsqlite.rs`).
//!
//! This static path was UNPROVEN by the T003 spike (which used the prebuilt
//! `.dylib`); it is proven here and by the crate's tests, which register a CRR and
//! call `crsql_as_crr` / `crsql_changes` through a `rusqlite` connection.

use std::path::PathBuf;
use std::process::Command;

/// Pinned cr-sqlite release (matches `vendor/cr-sqlite`, tag v0.16.3).
const CRSQLITE_COMMIT_SHA: &str = "0d62b52b4662ee1a762c9fd9264d48a91ab8df83";

/// `Path::canonicalize` on Windows returns an extended-length `\\?\` path that
/// MSVC's `cl.exe` cannot open (it fails with `C1083: Cannot open source file`
/// when such a path is handed to the C compiler via the `cc` crate). Strip the
/// `\\?\` verbatim prefix so downstream tooling gets a plain absolute path.
/// No-op on non-Windows (macOS/Linux paths are already plain).
fn plain_canonical(p: PathBuf) -> std::io::Result<PathBuf> {
    let canonical = p.canonicalize()?;
    #[cfg(windows)]
    {
        let s = canonical.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return Ok(PathBuf::from(stripped));
        }
    }
    Ok(canonical)
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // repo_root/vendor/cr-sqlite/core
    let vendor_core = plain_canonical(manifest.join("../../vendor/cr-sqlite/core"))
        .expect("vendored cr-sqlite/core must exist");

    let bundle_static = vendor_core.join("rs/bundle_static");
    let c_src = vendor_core.join("src");
    let sqlite_hdr = vendor_core.join("src/sqlite");

    // Rebuild triggers.
    println!("cargo:rerun-if-changed=build.rs");
    // Directory watch (cargo scans it recursively), so the C shims AND the vendored
    // SQLite headers under `src/sqlite` — which `cc` includes below — all trigger a
    // rebuild. An enumerated file list silently missed the header dir.
    println!("cargo:rerun-if-changed={}", c_src.display());
    println!(
        "cargo:rerun-if-changed={}",
        bundle_static.join("src/lib.rs").display()
    );
    // Watch the vendored Rust bundle sources so YapStack vendor patches (see
    // vendor/cr-sqlite/YAPSTACK_PATCHES.md) actually trigger a rebuild of the
    // static archive. Without these, edits to the CRR engine / capi shim were
    // silently ignored and a stale `libcrsql_bundle_static.a` would be relinked.
    for dir in [
        vendor_core.join("rs/core/src"),
        vendor_core.join("rs/bundle/src"),
        vendor_core.join("rs/sqlite-rs-embedded/sqlite3_capi/src"),
        vendor_core.join("rs/sqlite-rs-embedded/sqlite_nostd/src"),
    ] {
        println!("cargo:rerun-if-changed={}", dir.display());
    }

    // --- 1. Build the vendored Rust static bundle with the pinned nightly. ---
    let target = std::env::var("TARGET").unwrap();
    let cr_target = out_dir.join("crbuild");
    let status = Command::new("cargo")
        // The bundle's own rust-toolchain.toml selects nightly-2023-10-05. Clear
        // any inherited toolchain override so rustup honours the vendored pin, and
        // clear RUSTFLAGS so the outer workspace's flags never reach the old nightly.
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("RUSTC")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_BUILD_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        // Set by Xcode to the iOS SDK, which the nested build's own build scripts,
        // host programs, can't link against. rustc finds the right SDK for each target.
        .env_remove("SDKROOT")
        // The bindgen it uses passes this Rust target to clang as `arm64-apple-ios-sim`,
        // which clang rejects. bindgen reads the variable for this target only.
        .env(
            "BINDGEN_EXTRA_CLANG_ARGS_aarch64_apple_ios_sim",
            "--target=arm64-apple-ios-simulator",
        )
        .env("CRSQLITE_COMMIT_SHA", CRSQLITE_COMMIT_SHA)
        .current_dir(&bundle_static)
        .args([
            "build",
            "--release",
            "--features",
            "static,omit_load_extension",
            "--target",
            &target,
            "--target-dir",
        ])
        .arg(&cr_target)
        .status()
        .unwrap_or_else(|e| {
            panic!(
                "failed to spawn cargo for the vendored cr-sqlite static bundle \
                 (is rustup + the pinned nightly-2023-10-05 toolchain installed?): {e}"
            )
        });
    assert!(
        status.success(),
        "building the vendored cr-sqlite Rust static bundle failed. This crate \
         static-links cr-sqlite v0.16.3, whose Rust half needs the pinned \
         nightly-2023-10-05 toolchain (declared in \
         vendor/cr-sqlite/core/rs/bundle_static/rust-toolchain.toml). Install it: \
         `rustup toolchain install nightly-2023-10-05 --target {target}`."
    );

    let rust_lib_dir = cr_target.join(&target).join("release");
    // MSVC has no `lib` prefix and uses the `.lib` extension (`crsql_bundle_static.lib`),
    // while unix uses the GNU archive form (`libcrsql_bundle_static.a`). The
    // `cargo:rustc-link-lib=static=` LINK directive below stays the same logical name on
    // both: cargo/rustc reattach the platform prefix/extension for linking.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let static_lib_file = if target_os == "windows" && target_env == "msvc" {
        "crsql_bundle_static.lib"
    } else {
        "libcrsql_bundle_static.a"
    };
    assert!(
        rust_lib_dir.join(static_lib_file).exists(),
        "expected {} at {}",
        static_lib_file,
        rust_lib_dir.display()
    );

    // --- 2. Compile the C shims bound directly to SQLite (SQLITE_CORE). ---
    let mut cc = cc::Build::new();
    cc.define("SQLITE_CORE", None)
        .define("HAVE_GETHOSTUUID", "0")
        .include(&c_src)
        .include(&sqlite_hdr)
        .file(c_src.join("crsqlite.c"))
        .file(c_src.join("changes-vtab.c"))
        .file(c_src.join("ext-data.c"))
        .warnings(false)
        .flag_if_supported("-Wno-unused-parameter");
    cc.compile("crsqlite_c");

    // --- 3. Link the Rust static bundle. ---
    println!("cargo:rustc-link-search=native={}", rust_lib_dir.display());
    println!("cargo:rustc-link-lib=static=crsql_bundle_static");
}
