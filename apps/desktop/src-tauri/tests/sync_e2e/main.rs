// SPDX-License-Identifier: AGPL-3.0-only
//! End-to-end sync test: headless copies of the desktop app's sync code against a running
//! relay. How to run it, and what it needs, is in docs/DEVELOPMENT.md.
//!
//! This binary is both the test and the devices: it starts copies of itself, one per device,
//! because the app keeps its sync state in process-wide statics.

mod device;
mod key_change;
mod pairing;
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

/// Whether to run a scenario: all of them if nothing is `wanted`, else those whose name contains
/// one of the words. One the app can't pass yet needs a word that starts with `key-change`.
fn chosen(name: &str, waits: bool, wanted: &[String]) -> bool {
    let asked = |w: &String| name.contains(w.as_str()) && (!waits || w.starts_with("key-change"));
    (wanted.is_empty() && !waits) || wanted.iter().any(asked)
}

fn run(address: &str, wanted: &[String]) -> Result<bool, String> {
    let mut world = World::new(address)?;
    println!("devices are in {}", world.folder().display());
    scenarios::isolation(&mut world)?;
    println!("isolation: a device that opens a path outside its folder is killed");

    let mut reports = Vec::new();
    let all = scenarios::ALL.iter().map(|s| (s, false));
    let waiting = key_change::WAITING.iter().map(|s| (s, true));
    for ((name, scenario), waits) in all.chain(waiting) {
        if !chosen(name, waits, wanted) {
            if waits {
                println!("waits: {name}");
            }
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
