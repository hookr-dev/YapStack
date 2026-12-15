//! The MCP handler. Every request re-reads `agents.json`, so the switch and
//! the view take effect on the next call; a watcher tells the client when
//! the tool, prompt and resource lists change.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, GetPromptRequestParams,
    GetPromptResponse, Implementation, ListPromptsResult, ListResourceTemplatesResult,
    ListResourcesResult, ListToolsResult, PaginatedRequestParams, ReadResourceRequestParams,
    ReadResourceResponse, ReadResourceResult, ResourceContents, ServerCapabilities, ServerConfig,
};
use rmcp::service::{NotificationContext, Peer, RequestContext};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use yapstack_library::{paths, Access, Error, Library};

use crate::activity::{self, Line, Request};
use crate::instructions::{off_notice, server_instructions};
use crate::prompts::{self, PromptName};
use crate::resources::{self, ResourceUri};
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

    /// Records the request in the activity log. A read that can't be
    /// recorded returns `log_failed` instead of its data, so the log never
    /// under-reports what an app read.
    fn logged<T, E>(
        &self,
        request: Request,
        outcome: Result<(T, Vec<String>), E>,
        log_failed: impl FnOnce(String) -> E,
    ) -> Result<T, E> {
        let ids: &[String] = outcome.as_ref().map_or(&[], |(_, ids)| ids);
        let written = activity::append(
            &self.app_dir,
            &Line {
                client: &self.client,
                request,
                ok: outcome.is_ok(),
                results: ids.len(),
                ids,
            },
        );
        match (outcome, written) {
            (Ok(_), Err(e)) => Err(log_failed(format!(
                "YapStack couldn't record this request in its activity log ({e}), so it \
                 returned nothing."
            ))),
            (Ok((value, _)), Ok(())) => Ok(value),
            (Err(e), _) => Err(e),
        }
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
                blocking(move || tools::run(tool, &library, &view, args))
                    .await
                    .map_err(|e| e.to_string())
            }
        };
        let outcome = outcome.map(|o| (o.text, o.ids));
        match self.logged(Request::Tool(tool.name()), outcome, |e| e) {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(msg) => text_error(msg),
        }
    }
}

fn text_error(msg: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(msg)])
}

/// Runs library work on the blocking pool.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(Error::Invalid(format!("The query failed: {e}"))))
}

/// Sends the list-changed notifications whenever this client's access
/// changes, until the client goes away.
async fn watch(server: Server, peer: Peer<RoleServer>) {
    let mut last = server.access();
    let mut tick = tokio::time::interval(WATCH_INTERVAL);
    loop {
        tick.tick().await;
        let now = server.access();
        if now != last {
            last = now;
            let sent = peer.notify_tool_list_changed().await.is_ok()
                && peer.notify_prompt_list_changed().await.is_ok()
                && peer.notify_resource_list_changed().await.is_ok();
            if !sent {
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
                .enable_prompts()
                .enable_prompts_list_changed()
                .enable_resources()
                .enable_resources_list_changed()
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

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        let prompts = match self.access() {
            Access::Off(_) => Vec::new(),
            Access::On(view) => prompts::listed(&view),
        };
        Ok(ListPromptsResult::with_all_items(prompts))
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        let invalid = |msg: String| ErrorData::invalid_params(msg, None);
        let Some(name) = PromptName::from_name(&request.name) else {
            return Err(invalid(format!(
                "There is no prompt named \"{}\".",
                request.name
            )));
        };
        let outcome = match self.access() {
            Access::Off(off) => Err(invalid(off_notice(off))),
            Access::On(view) => prompts::get(&view, &request.name, request.arguments)
                .map(|prompt| (prompt, Vec::new()))
                .map_err(invalid),
        };
        self.logged(Request::Prompt(name.name()), outcome, invalid)
            .map(Into::into)
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let resources = match self.access() {
            Access::Off(_) => Vec::new(),
            Access::On(view) => resources::listed(&view),
        };
        Ok(ListResourcesResult::with_all_items(resources))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        let templates = match self.access() {
            Access::Off(_) => Vec::new(),
            Access::On(view) => resources::templates(&view),
        };
        Ok(ListResourceTemplatesResult::with_all_items(templates))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let Some(uri) = ResourceUri::parse(&request.uri) else {
            return Err(ErrorData::resource_not_found(
                format!("There is no resource {}.", request.uri),
                None,
            ));
        };
        let outcome = match self.access() {
            Access::Off(off) => Err(ErrorData::invalid_params(off_notice(off), None)),
            Access::On(view) => {
                let (library, target) = (self.library.clone(), uri.clone());
                blocking(move || resources::read(&library, &view, &target))
                    .await
                    .map(|read| (read.text, read.ids))
                    .map_err(|e| match e {
                        Error::NotFound(msg) => ErrorData::resource_not_found(msg, None),
                        other => ErrorData::invalid_params(other.to_string(), None),
                    })
            }
        };
        let text = self.logged(Request::Resource(uri.label()), outcome, |msg| {
            ErrorData::internal_error(msg, None)
        })?;
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(text, request.uri).with_mime_type("text/markdown")
        ])
        .into())
    }

    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        tokio::spawn(watch(self.clone(), context.peer));
    }
}
