// SPDX-License-Identifier: AGPL-3.0-only
//! End-to-end sync test: headless copies of the desktop app's sync code against a running
//! relay. How to run it, and what it needs, is in docs/DEVELOPMENT.md.
//!
//! This binary is both the test and the devices: it starts copies of itself, one per device,
//! because the app keeps its sync state in process-wide statics.

mod device;
mod key_change;
mod relay;
mod scenarios;
mod world;

use std::path::Path;
use std::process::ExitCode;

use world::{Report, World};

/// The relay address. Without it the test does nothing.
const RELAY_VAR: &str = "YAPSTACK_E2E_RELAY";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, root] = args.as_slice() {
        if flag == device::DEVICE_FLAG {
            return match yapstack_desktop_lib::run_sync_e2e_device(Path::new(root)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            };
        }
    }
    let Ok(address) = std::env::var(RELAY_VAR) else {
        println!("sync_e2e: skipped, because {RELAY_VAR} is not set (docs/DEVELOPMENT.md)");
        return ExitCode::SUCCESS;
    };
    match run(&address, &args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("sync_e2e: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Run every scenario whose name contains one of `wanted` (all of them if it's empty).
fn run(address: &str, wanted: &[String]) -> Result<bool, String> {
    let mut world = World::new(address)?;
    println!("devices are in {}", world.folder().display());
    scenarios::isolation(&mut world)?;
    println!("isolation: a device that opens a path outside its folder is killed");

    let mut reports = Vec::new();
    // Those the app can't pass yet run only when they are asked for by name.
    let waiting = key_change::WAITING.iter().filter(|_| !wanted.is_empty());
    for (name, scenario) in scenarios::ALL.iter().chain(waiting) {
        if !wanted.is_empty() && !wanted.iter().any(|w| name.contains(w.as_str())) {
            continue;
        }
        println!("\n== {name}");
        let started = std::time::Instant::now();
        let mut report = Report::new(name);
        if let Err(e) = scenario(&mut world, &mut report) {
            report.fail(&e);
        }
        world.stop_devices();
        println!("   {} in {:.0?}", report.result(), started.elapsed());
        reports.push(report);
    }

    println!();
    for report in &reports {
        println!("{:<8} {}", report.result(), report.name);
        for problem in &report.problems {
            println!("         - {problem}");
        }
    }
    let passed = !reports.is_empty() && reports.iter().all(|r| r.problems.is_empty());
    if !passed {
        println!(
            "\nThe devices' folders and logs are kept in {}",
            world.keep().display()
        );
    }
    Ok(passed)
}
