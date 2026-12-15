// SPDX-License-Identifier: AGPL-3.0-only
//! `yapstack-mcp`: a read-only stdio MCP server over the local YapStack
//! library (ADR 0009). Each AI app launches its own copy with `--client <id>`.
//! It reads `agents.json` on every request, opens the database read-only per
//! call, logs each request without content, and makes no network connection.

use std::path::PathBuf;
use std::process::ExitCode;

use rmcp::ServiceExt;

mod activity;
mod instructions;
mod prompts;
mod resources;
mod server;
mod tools;

const USAGE: &str = "usage: yapstack-mcp [--client <id>]";

struct Args {
    client: String,
    app_dir: PathBuf,
}

/// `--app-dir <path>` is for tests: it replaces the app's config directory,
/// which holds the database, `agents.json` and the activity log.
fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut client = yapstack_library::agents::OTHER_CLIENT.to_owned();
    let mut app_dir = None;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--client" => client = value()?,
            "--app-dir" => app_dir = Some(PathBuf::from(value()?)),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let app_dir = app_dir
        .or_else(yapstack_library::paths::app_config_dir)
        .ok_or("can't find the YapStack data folder: HOME (or APPDATA) is not set")?;
    Ok(Args { client, app_dir })
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(msg) => {
            eprintln!("yapstack-mcp: {msg}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let result = runtime.block_on(async {
        let service = server::Server::new(args.client, args.app_dir)
            .serve((tokio::io::stdin(), tokio::io::stdout()))
            .await
            .map_err(|e| e.to_string())?;
        service.waiting().await.map_err(|e| e.to_string())
    });
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yapstack-mcp: {e}");
            ExitCode::FAILURE
        }
    }
}
