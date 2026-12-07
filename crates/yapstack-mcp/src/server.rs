//! The MCP handler. Every request re-reads `agents.json`, so the switch and
//! the view take effect on the next call; a watcher tells the client when
//! the tool list changes.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::service::{NotificationContext, Peer, RequestContext};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use yapstack_library::{paths, Access, Library};

use crate::activity::{self, Line};
use crate::instructions::{off_notice, server_instructions};
use crate::tools::{self, ToolName};

/// How often a running server checks `agents.json` for changes.
const WATCH_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct Server {
    client: Arc<str>,
    app_dir: Arc<PathBuf>,
    library: Library,
}

impl Server {
    pub fn new(client: String, app_dir: PathBuf) -> Self {
        Server {
            library: Library::new(app_dir.join(paths::DB_FILE)),
            client: client.into(),
            app_dir: Arc::new(app_dir),
        }
    }

    fn access(&self) -> Access {
        Access::read(&self.app_dir, &self.client)
    }

    async fn call(&self, request: CallToolRequestParams) -> CallToolResult {
        let Some(tool) = ToolName::from_name(&request.name) else {
            return text_error(format!(
                "There is no tool named \"{}\". The tools are: {}.",
                request.name,
                ToolName::ALL.map(ToolName::name).join(", ")
            ));
        };
        let outcome = match self.access() {
            Access::Off(off) if tool == ToolName::Status => tools::Outcome::new(
                serde_json::json!({ "agent_access": "off", "message": off_notice(off) }),
                Vec::new(),
            )
            .map_err(|e| e.to_string()),
            Access::Off(off) => Err(off_notice(off)),
            Access::On(view) => {
                let library = self.library.clone();
                let args = request.arguments;
                match tokio::task::spawn_blocking(move || tools::run(tool, &library, &view, args))
                    .await
                {
                    Ok(result) => result.map_err(|e| e.to_string()),
                    Err(e) => Err(format!("The query failed: {e}")),
                }
            }
        };
        let line = Line {
            client: &self.client,
            tool: tool.name(),
            ok: outcome.is_ok(),
            results: outcome.as_ref().map_or(0, |o| o.ids.len()),
            ids: outcome.as_ref().map_or(&[], |o| &o.ids),
        };
        let logged = activity::append(&self.app_dir, &line);
        match (outcome, logged) {
            (Ok(_), Err(e)) => text_error(format!(
                "YapStack couldn't record this request in its activity log ({e}), so it \
                 returned nothing."
            )),
            (Ok(o), Ok(())) => CallToolResult::success(vec![ContentBlock::text(o.text)]),
            (Err(msg), _) => text_error(msg),
        }
    }
}

fn text_error(msg: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(msg)])
}

/// Sends `tools/list_changed` whenever this client's access changes, until
/// the client goes away.
async fn watch(server: Server, peer: Peer<RoleServer>) {
    let mut last = server.access();
    let mut tick = tokio::time::interval(WATCH_INTERVAL);
    loop {
        tick.tick().await;
        let now = server.access();
        if now != last {
            last = now;
            if peer.notify_tool_list_changed().await.is_err() {
                return;
            }
        }
    }
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
        )
        .with_server_info(Implementation::new("yapstack", env!("CARGO_PKG_VERSION")))
        .with_instructions(server_instructions(&self.access()))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = match self.access() {
            Access::Off(_) => vec![ToolName::Status.tool()],
            Access::On(_) => ToolName::ALL.map(ToolName::tool).to_vec(),
        };
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        Ok(self.call(request).await.into())
    }

    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        tokio::spawn(watch(self.clone(), context.peer));
    }
}
