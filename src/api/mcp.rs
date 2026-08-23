//! The Model Context Protocol, over HTTP.
//!
//! The same ten tools as [`crate::api::ai`], spoken as MCP, so a client that already knows the
//! protocol — Claude, an SDK agent, an IDE — points at `http://controller:7420/mcp` and has
//! the house with no Juno-specific integration in between. The `ai` repo does not use this:
//! it has `/tools` and `/calls`, which are cheaper, and the token budget is why. Everything
//! that is *not* `ai` needs this, and the alternative is a shim per client.
//!
//! # The protocol is the SDK's
//!
//! This was two hundred lines of hand-written JSON-RPC: envelopes, error codes, batch framing,
//! a hard-coded revision string. All of it is `rmcp`'s now — the official Rust SDK — mounted
//! as a tower service on the same router as everything else.
//!
//! Worth a dependency for a reason that has little to do with line count. MCP is a *moving*
//! specification with a versioned handshake, and a controller speaking a revision it
//! hand-rolled in some particular month drifts out from under its clients silently. The
//! evidence was already in the old code: it framed JSON-RPC batches, and revision 2025-06-18 —
//! the one it announced at `initialize` — had removed them.
//!
//! # What is left here
//!
//! The house. Everything below translates between Juno's tool surface and MCP's shapes, and
//! nothing below decides anything about the protocol.
//!
//! Tool calls run on a blocking thread. Dispatch, the rule engine and the drivers are ordinary
//! synchronous code — the driver ABI is `extern "C"` and could not be awaited even if they were
//! not — so the async edge stops here, exactly as it does for every other route.

use crate::api::ai;
use crate::runtime::Runtime;
use parking_lot::Mutex;
use rmcp::ErrorData as McpError;
use rmcp::RoleServer;
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerInfo, Tool,
};
use rmcp::service::RequestContext;
use serde_json::{Value, json};
use std::sync::Arc;

/// What a `/mcp` request can reach.
#[derive(Clone)]
pub struct House {
    rt: Arc<Mutex<Runtime>>,
    io: Arc<Mutex<crate::transport::Io>>,
    store: Option<Arc<Mutex<crate::house::store::Store>>>,
}

/// Mount MCP on a router.
///
/// Stateless: no session is kept between requests. A controller whose whole job is to stay up
/// should not hold conversation state for a client that may never come back, and the spec
/// agrees — revision `2026-07-28` removed sessions outright.
pub fn service(
    rt: Arc<Mutex<Runtime>>,
    io: Arc<Mutex<crate::transport::Io>>,
    store: Option<Arc<Mutex<crate::house::store::Store>>>,
) -> rmcp::transport::streamable_http_server::StreamableHttpService<
    House,
    rmcp::transport::streamable_http_server::session::local::LocalSessionManager,
> {
    let house = House { rt, io, store };
    let mut config =
        rmcp::transport::streamable_http_server::tower::StreamableHttpServerConfig::default();

    // The SDK defaults to accepting `Host: localhost | 127.0.0.1 | ::1`, which is right for a
    // desktop MCP server and wrong for this: a controller is reached at `192.168.1.50:7420` or
    // `juno.local`, and every client on the LAN would have been told 403 by a check meant to
    // stop something else entirely.
    //
    // That check exists to stop a web page tricking a *browser* into talking to a service on
    // the victim's own machine. It is not what is protecting this endpoint, and it never was:
    // the whole API answers any origin with no authentication at all, which is a deliberate
    // choice for a service on a trusted network and is written down as such at the top of
    // `crate::api`. Narrowing this one door would not have secured the building.
    //
    // So: whatever the controller is reached by. When the API grows authentication — the
    // moment it fronts anything but a LAN — this becomes an allow-list from the same
    // configuration, not a separate answer.
    config.allowed_hosts = Vec::new();

    // No session kept between requests, and no SSE framing for a plain request-response tool
    // call. A controller whose whole job is to stay up should not hold conversation state for a
    // client that may never come back — and the spec agrees, having removed sessions outright
    // in revision `2026-07-28`. The SDK still defaults them on for older clients, so this says
    // otherwise explicitly rather than relying on which revision a client happens to ask for.
    config.legacy_session_mode = false;
    config.json_response = true;

    rmcp::transport::streamable_http_server::StreamableHttpService::new(
        move || Ok(house.clone()),
        Default::default(),
        config,
    )
}

impl ServerHandler for House {
    fn get_info(&self) -> ServerInfo {
        // Built by mutation rather than as a literal: the type is `#[non_exhaustive]`, which
        // is the SDK saying the handshake will grow fields. Taking its default and setting what
        // we mean is what lets that happen without this file having to be edited.
        let mut info = ServerInfo::default();
        // The SDK's revision, not a string of ours. This is the whole point of the dependency:
        // when the spec moves, this moves with it rather than going on announcing something it
        // no longer speaks.
        info.protocol_version = ProtocolVersion::LATEST;
        info.capabilities = ServerCapabilities::builder().enable_tools().build();
        info.server_info = Implementation::new("juno-core", env!("CARGO_PKG_VERSION"));
        info.instructions = Some(
            "Control this house: rooms, devices, and rules. Only the commands a device \
             actually reports are valid — read a room before acting in it."
                .into(),
        );
        info
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        // Built from the same definitions the HTTP tool surface serves, so the two cannot come
        // to describe different houses.
        let tools = ai::mcp_tools()
            .as_array()
            .map(|list| list.iter().filter_map(as_tool).collect())
            .unwrap_or_default();
        let mut listed = ListToolsResult::default();
        listed.tools = tools;
        Ok(listed)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.to_string();
        // A name nobody serves is a malformed request, and the only thing here that earns a
        // protocol error. Everything else a tool has to say, it says in its result.
        if ai::tool(&name).is_none() {
            return Err(McpError::invalid_params(
                format!("no such tool `{name}`"),
                None,
            ));
        }

        let house = self.clone();
        let arguments = request
            .arguments
            .map(Value::Object)
            .unwrap_or_else(|| json!({}));

        let outcome = crate::api::in_the_house(move || {
            let asked_room = arguments
                .get("room")
                .and_then(Value::as_str)
                .map(str::to_string);
            let call = ai::ToolCall {
                name,
                arguments: arguments.clone(),
            };
            let outcome = {
                let mut rt = house.rt.lock();
                let held = house.store.as_ref().map(|s| s.lock());
                let room = asked_room
                    .as_deref()
                    .and_then(|r| ai::resolve_room(&rt.project, r).ok());
                let outcome = ai::execute(
                    &mut rt,
                    &call,
                    &ai::Ctx {
                        room,
                        // An MCP client is somebody's assistant, and what reaches it was said
                        // out loud to something. The same surface the intent log below records,
                        // named once here so the two cannot drift.
                        surface: crate::runtime::Surface::Voice,
                        store: held.as_deref(),
                        person: None,
                        evidence: None,
                    },
                );

                // The same intent log the HTTP call path writes. Recorded here because an MCP
                // client is a person's assistant just as much as the built-in one is, and a
                // request that failed is worth the same whichever door it came in by. `said`
                // is empty: MCP carries the arguments, never the sentence.
                if let Some(store) = held.as_deref() {
                    let intent = ai::intent_of(
                        &call,
                        &outcome,
                        room,
                        "",
                        crate::runtime::Surface::Voice.tag(),
                    );
                    if let Err(e) = store.record_intent(&intent) {
                        tracing::error!("could not record the intent: {e:#}");
                    }
                }
                outcome
            };

            // Carry out what the tool queued and write down what it changed. Only a call can
            // change the house, so only a call settles.
            crate::api::settle(&house.rt, &house.io, house.store.as_ref(), true);
            outcome
        })
        .await;

        // A tool that refused is a *result*, not a protocol error — the model is meant to read
        // it and try again. Collapsing the two turns a recoverable "no such device" into a
        // dropped connection.
        let answer = if ai::failed(&outcome) {
            CallToolResult::structured_error(outcome)
        } else {
            CallToolResult::structured(outcome)
        };
        Ok(answer.into())
    }
}

/// One of `ai`'s tool definitions, as MCP describes a tool.
///
/// Close to a rename, which is not an accident: `mcp_tools` was written to be handed to a
/// protocol, and this is where that pays off.
fn as_tool(defined: &Value) -> Option<Tool> {
    let name = defined.get("name")?.as_str()?.to_string();
    let schema = defined
        .get("inputSchema")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    Some(Tool::new(
        name,
        defined
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        Arc::new(schema),
    ))
}
