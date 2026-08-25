//! A turn of conversation, relayed to the AI server.
//!
//! ```text
//!   POST /ask   {said, room, person, surface, sessionId}  ->  {reply, tool_calls, …}
//! ```
//!
//! # Why this hop exists at all
//!
//! The AI server already serves exactly this route, and until now everything that wanted it
//! talked to the server directly: the configurator through a Vite proxy, the phone through a
//! subnet sweep it wrote itself. Both work on a bench and neither is a way to ship a phone app.
//!
//! - **A phone can only be told about one address.** Making it find two services means finding
//!   two services on a captive-portal Wi-Fi, on a guest VLAN, on cellular — twice the discovery
//!   for a component the resident has never heard of. The controller has already been found; it
//!   knows where the AI server is, and it is on the same LAN as it.
//! - **The reasoning layer is optional and moves.** It is the one part of Juno that wants a GPU,
//!   so it is the part most likely to be on a different box from the controller — or absent
//!   entirely. A client that hardcodes its address is a client that breaks when somebody moves
//!   the models, and one that sweeps the subnet is a client that finds a NAS.
//! - **A refusal has to say which thing is missing.** "No AI server on this network — start one,
//!   or set JUNO_AI" is actionable; a connection refused from an address the phone guessed is not.
//!
//! So the controller relays. Same shape as [`super::terminal`], which relays a websocket to
//! `netmon` for a comparable reason: the client talks to the thing it already talks to.
//!
//! # What this deliberately does not do
//!
//! Interpret the turn. The body goes up as it arrived and the answer comes back as it was given —
//! no room resolution, no prompt, no opinion about what was said. Core has one opinion about the
//! house and it is expressed through tools the AI server calls back into (`/tools`, `/calls`);
//! a second one composed on the way past would be exactly the split brain the AI layer exists to
//! prevent.
//!
//! It also does not transcribe. There is no audio on this route: a speaker's audio goes to
//! `voice-switch`, which owns every endpoint socket, and a phone has a perfectly good recogniser
//! built into the OS. Adding an upload path here would be a third implementation of a boundary
//! that already has two.
//!
//! # Why it is an axum route rather than an arm of `route`
//!
//! [`super::route`] runs inside the house lock, and a turn takes as long as a local model takes —
//! seconds on a good day, and the first turn after a cold start is however long the weights take
//! to load. Holding the lock for that would stop every screen in the house until the model
//! answered. This never takes it: it has nothing to read from the project.
//!
//! ponytail: one request in, one answer out, no streaming. A token stream would be nicer to look
//! at on a phone, and it is a second protocol through here — upgrade this when something actually
//! renders partial replies.

use axum::response::{IntoResponse, Response};
use std::time::Duration;

/// How long to wait for an answer.
///
/// Long, and deliberately so. The short deadlines in [`crate::transport::http`] are sized for a
/// device on a LAN, where six seconds of silence means the thing is gone. A model is not a device:
/// a cold first turn loads weights off an SD card, and cutting it off at six seconds would make
/// the assistant look broken in precisely the moment it is starting up. The client's own timeout
/// is the one a person waits on; this only has to be longer than a turn that is going to succeed.
const TURN: Duration = Duration::from_secs(120);

/// The agent for the AI server: one connection pool, one long deadline.
///
/// Its own rather than [`crate::transport::Http`]'s, which pools per certificate policy and would
/// have meant giving every device on the LAN a two-minute read timeout to accommodate one service.
fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_connect(Some(crate::transport::CONNECT_TIMEOUT))
                .timeout_recv_response(Some(TURN))
                .timeout_recv_body(Some(TURN))
                .max_redirects(0)
                .max_redirects_will_error(false)
                // The AI server's own refusals are JSON with a status on them, and this route
                // hands both back untouched. Treating a 503 as a transport error here would turn
                // "the speech model is not loaded" into "the AI server did not answer".
                .http_status_as_error(false)
                .user_agent("juno-controller")
                .build(),
        )
    })
}

pub async fn ask(body: axum::body::Bytes) -> Response {
    relay("/ask", body).await
}

/// ponytail: `/ask` only. Core's own `/conversation/forget` already clears the history a client
/// can see, and the AI server keeps a session cache of its own that nothing here tells to drop —
/// same seam the configurator has always had. Relay that too when a stale session actually shows
/// up on somebody's screen, rather than guessing at it now.
async fn relay(path: &'static str, body: axum::body::Bytes) -> Response {
    // On a blocking pool, because the client is blocking and a turn is long. Doing it on the
    // async runtime's worker would park one of a small number of threads for two minutes and
    // stop the controller answering anything else — the failure would look like the house
    // freezing whenever somebody asked a question.
    let answer = tokio::task::spawn_blocking(move || send(path, &body)).await;

    match answer {
        Ok(Ok((status, body))) => super::json_body(status, body),
        Ok(Err(error)) => super::json_body(
            axum::http::StatusCode::SERVICE_UNAVAILABLE.as_u16(),
            serde_json::json!({ "error": error }).to_string(),
        ),
        // The blocking task panicked. Say so as a refusal rather than dropping the connection:
        // a phone that gets no answer at all shows a network error, which sends whoever is
        // holding it to the wrong logs.
        Err(e) => super::json_body(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
            serde_json::json!({ "error": format!("the relay to the AI server failed: {e}") })
                .to_string(),
        ),
    }
    .into_response()
}

/// One request to the AI server. `Ok` carries its status and body exactly as it sent them.
fn send(path: &str, body: &[u8]) -> Result<(u16, String), String> {
    use crate::site::agents::Agent;
    let Some(base) = crate::site::agents::find(Agent::Assistant) else {
        return Err(format!(
            "no {} was found on this network — start one, or set {}",
            Agent::Assistant.label(),
            Agent::Assistant.variable()
        ));
    };

    let response = agent()
        .post(format!("{base}{path}"))
        .content_type("application/json")
        .send(body)
        .map_err(|e| format!("the {} did not answer: {e}", Agent::Assistant.label()))?;

    let status = response.status().as_u16();
    let text = response
        .into_body()
        .read_to_string()
        .map_err(|e| format!("the {} answered unreadably: {e}", Agent::Assistant.label()))?;
    Ok((status, text))
}
