//! Turning a stream of bytes back into whole events.
//!
//! Every one of these is a way a real socket cuts a stream. A read lands wherever the network
//! decided, so the framer is fed the same stream in different pieces and has to produce the
//! same events each time — a driver that got half a JSON array would drop the update, and the
//! bulb it described would sit wrong until somebody touched it.

use junod::transport::sse::{Sse, is_stream_request, open_request};

/// The headers a bridge sends before the first event.
const HEAD: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n";

#[test]
fn headers_are_read_and_dropped_before_the_first_event() {
    let mut sse = Sse::new();
    assert!(sse.feed(HEAD).is_empty(), "the headers are not an event");
    assert!(sse.is_event_stream(), "and they said this is a stream");

    let events = sse.feed("data: [{\"id\":\"L1\"}]\n\n");
    assert_eq!(
        events,
        vec!["[{\"id\":\"L1\"}]"],
        "the payload, without the field name"
    );
}

/// The case that matters most: one event split across three reads.
#[test]
fn an_event_split_across_reads_is_held_until_it_is_whole() {
    let mut sse = Sse::new();
    sse.feed(HEAD);

    assert!(
        sse.feed("data: [{\"id\":").is_empty(),
        "half an event is not an event"
    );
    assert!(
        sse.feed("\"L1\",\"on\":true}]").is_empty(),
        "still not finished"
    );
    let events = sse.feed("\n\n");
    assert_eq!(
        events,
        vec!["[{\"id\":\"L1\",\"on\":true}]"],
        "whole, once the blank line lands"
    );
}

/// And the other way round: several events in one read.
#[test]
fn several_events_in_one_read_come_back_separately() {
    let mut sse = Sse::new();
    sse.feed(HEAD);

    let events = sse.feed("data: one\n\ndata: two\n\ndata: three\n\n");
    assert_eq!(events, vec!["one", "two", "three"]);
}

/// A keep-alive is the server saying the socket is still there. It is not news.
#[test]
fn keep_alives_and_bookkeeping_lines_are_not_events() {
    let mut sse = Sse::new();
    sse.feed(HEAD);

    assert!(sse.feed(": hi\n\n").is_empty(), "a comment is not an event");
    assert!(
        sse.feed("id: 1756\nevent: update\n\n").is_empty(),
        "nor is an id with no data"
    );

    // The same block *with* data is, and the bookkeeping around it is dropped.
    let events = sse.feed("id: 1757\nevent: update\ndata: [{\"id\":\"L2\"}]\n\n");
    assert_eq!(events, vec!["[{\"id\":\"L2\"}]"]);
}

/// Hue sends `\n\n`; something in between may rewrite it. Both end an event.
#[test]
fn either_line_ending_ends_an_event() {
    let mut sse = Sse::new();
    sse.feed(HEAD);
    assert_eq!(sse.feed("data: unix\n\n"), vec!["unix"]);
    assert_eq!(sse.feed("data: dos\r\n\r\n"), vec!["dos"]);
}

/// A multi-line payload is one event, joined — that is what the spec says and what a bridge
/// splitting a long array relies on.
#[test]
fn a_payload_over_several_data_lines_is_one_event() {
    let mut sse = Sse::new();
    sse.feed(HEAD);
    assert_eq!(
        sse.feed("data: first\ndata: second\n\n"),
        vec!["first\nsecond"]
    );
}

/// The stream that never was. A wrong path or a missing key answers with an ordinary response,
/// and swallowing it would leave the driver waiting for events that are never coming.
#[test]
fn a_response_that_is_not_a_stream_is_refused_rather_than_eaten() {
    let mut sse = Sse::new();
    let events = sse.feed("HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n{}");
    assert!(events.is_empty());
    assert!(!sse.is_event_stream());
    assert!(
        sse.refused(),
        "and it says so, so the bytes can be handed over unframed"
    );
}

/// Headers can be split too — the status line and the content type in separate reads.
#[test]
fn headers_split_across_reads_still_resolve() {
    let mut sse = Sse::new();
    assert!(sse.feed("HTTP/1.1 200 OK\r\nContent-Ty").is_empty());
    assert!(!sse.is_event_stream(), "undecided until the blank line");
    assert!(sse.feed("pe: text/event-stream\r\n\r\n").is_empty());
    assert!(sse.is_event_stream());
    assert_eq!(sse.feed("data: ok\n\n"), vec!["ok"]);
}

/// Only a request that asks for a stream gets framed. A Denon's telnet must go past untouched.
#[test]
fn only_a_stream_request_turns_framing_on() {
    assert!(is_stream_request(&open_request(
        "10.0.0.2",
        "/eventstream/clip/v2",
        &[]
    )));
    assert!(!is_stream_request("PWON\r"));
    assert!(!is_stream_request(
        "GET /api/config HTTP/1.1\r\nHost: x\r\n\r\n"
    ));
}

/// The request carries what the bridge needs to answer, and asks for the right thing.
#[test]
fn the_open_request_is_a_well_formed_get() {
    let req = open_request(
        "10.0.0.2",
        "/eventstream/clip/v2",
        &[("hue-application-key".into(), "secret".into())],
    );
    assert!(req.starts_with("GET /eventstream/clip/v2 HTTP/1.1\r\n"));
    assert!(req.contains("Host: 10.0.0.2\r\n"));
    assert!(req.contains("Accept: text/event-stream\r\n"));
    assert!(req.contains("hue-application-key: secret\r\n"));
    assert!(
        req.ends_with("\r\n\r\n"),
        "and it is finished, or the bridge waits for more"
    );
}
