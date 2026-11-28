pub mod analysis;
pub mod automation;
pub mod history;
pub mod media;
pub mod planner;
pub mod statistic;
pub mod time_block;
pub mod view;
pub mod wiki;

use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{
        GetPromptRequestParams, GetPromptResult, Implementation, ListPromptsResult,
        PaginatedRequestParams, ServerCapabilities, ServerInfo,
    },
    service::RequestContext,
};

use crate::{
    client::{ApiError, ZealotClient},
    config::Config,
};

const SERVER_INSTRUCTIONS: &str = "\
Zealot personal wiki and planner MCP v2. Use tools to read and write wiki items, \
manage planner dates, habits, comments, time blocks, media, schema, automation rules, \
and wiki analysis. Items have numeric ids, exact titles, ZealotScript/markdown content, \
JSON attributes, types, and graph links. Item parameters named `item` accept an id \
(`42` or `#42`) or an exact title.

Prefer browse-then-read. Multi-item tools return compact summary JSON by default: \
`browse_items`, `search_items`, `filter_items`, `get_linked_items`, and `get_plan` \
support `detail:\"meta\"`, `detail:\"summary\"`, or `detail:\"full\"`. Use \
`get_item` for one full item, or `get_item_outline` then `read_item` (one section \
or line range) for long content. `grep_items` finds lines across items or a subtree. \
List every item of a type with `browse_items` mode `root` plus `type_filter`. \
Paged list envelopes are `{count,next_offset,items}`; pass `offset:next_offset` \
until it is absent.

Dates are `YYYY-MM-DD`, ISO weeks are `YYYY-Wnn`, months are `YYYY-MM`, years are \
`YYYY`, and time-block times are `HH:MM`. Start daily planning with `day_dashboard`. \
Habit statuses are `Complete`, `Skip`, `Alternate`, and `Not Complete`. Use \
`add_journal_entry` only when the server has `ZEALOT_JOURNAL_ITEM` configured. \
Check `list_item_types` and `list_attribute_kinds` before inventing schema. \
Change content with `edit_item` (exact text) or `replace_section`, passing the \
`version` from your read as `expected_version` so a concurrent edit is never \
overwritten; use `append_to_item` for log-style additions.";

/// Parameters for a tool that takes none. Naming the empty struct makes the
/// server reject any argument instead of silently ignoring it.
#[derive(Debug, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

#[derive(Clone)]
pub struct ZealotServer {
    pub client: ZealotClient,
    pub journal_item: Option<String>,
}

impl ZealotServer {
    pub fn new(config: &Config) -> Self {
        Self {
            client: ZealotClient::new(config.url(), config.api_key()).with_client("mcp"),
            journal_item: config.journal_item.clone(),
        }
    }

    pub fn tool_router() -> ToolRouter<Self> {
        let mut router = Self::wiki_tool_router();
        router.merge(Self::planner_tool_router());
        router.merge(Self::automation_tool_router());
        router.merge(Self::media_tool_router());
        router.merge(Self::time_block_tool_router());
        router.merge(Self::statistic_tool_router());
        router.merge(Self::analysis_tool_router());
        router.merge(Self::view_tool_router());
        router.merge(Self::history_tool_router());
        router
    }
}

/// Map an upstream API error to an MCP error, naming the resource that was
/// being accessed so agents get an actionable message. 4xx errors are
/// `invalid_params` (the agent can correct its call); 5xx are `internal_error`.
pub fn err_ctx(resource: &str, e: ApiError) -> McpError {
    match e {
        ApiError::NotFound => McpError::invalid_params(format!("{resource} not found"), None),
        ApiError::Http { status, message } if status.is_client_error() => {
            McpError::invalid_params(format!("{resource}: {status}: {message}"), None)
        }
        ApiError::Http { status, message } => {
            McpError::internal_error(format!("{resource}: upstream {status}: {message}"), None)
        }
        e => McpError::internal_error(format!("{resource}: {e}"), None),
    }
}

/// Parse a `YYYY-MM-DD` date string into a friendly `invalid_params` error on failure.
pub fn parse_date(s: &str) -> Result<chrono::NaiveDate, McpError> {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| {
        McpError::invalid_params(format!("invalid date '{s}' (expected YYYY-MM-DD)"), None)
    })
}

/// The user's local calendar date. The MCP server runs on the user's machine,
/// so the process's local time zone is the user's.
pub fn local_today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

#[rmcp::tool_handler]
#[rmcp::prompt_handler]
impl ServerHandler for ZealotServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
        )
        .with_server_info(Implementation::new("zealot-mcp", env!("CARGO_PKG_VERSION")))
        .with_instructions(SERVER_INSTRUCTIONS)
    }

    /// Learns which harness is calling (`clientInfo.name`) so its edits show
    /// as `mcp: <name>` in history (Z-E17-013 R8).
    async fn initialize(
        &self,
        request: rmcp::model::InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::InitializeResult, McpError> {
        self.client.set_client(mcp_label(&request.client_info.name));
        if context.peer.peer_info().is_none() {
            context.peer.set_peer_info(request);
        }
        Ok(self.get_info())
    }
}

/// `mcp: <name>`, kept to what the server accepts (64 printable characters).
pub fn mcp_label(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(59)
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        "mcp".into()
    } else {
        format!("mcp: {clean}")
    }
}

#[cfg(test)]
mod label_tests {
    use super::mcp_label;

    #[test]
    fn labels_name_the_harness() {
        assert_eq!(mcp_label("claude-code"), "mcp: claude-code");
        assert_eq!(mcp_label(""), "mcp");
        assert_eq!(mcp_label("ñame"), "mcp: ame");
        assert!(mcp_label(&"x".repeat(200)).len() <= 64);
    }
}
