//! MQTT 3.1.1, client side, over a [`Line`].
//!
//! # Why core has a client and not a broker
//!
//! Every MQTT device a controller meets is already a broker or already has one: a Qolsys panel
//! runs its own and expects an IQ Remote to connect to it, a Zigbee2MQTT install has Mosquitto
//! beside it. Core is a client in both, and one connection per device is the whole topology —
//! nothing is shared, nothing is fanned out, and there is no server in this process to secure,
//! configure or leave listening.
//!
//! # What is borrowed and what is ours
//!
//! The **packets** are `mqtt-protocol`'s: it encodes and decodes 3.1.1 and refuses to build an
//! illegal one, which is worth more than the hundred lines it replaces — a variable-length
//! integer that is wrong at exactly 128 bytes desynchronises a stream for ever and does it
//! silently. It is a codec and nothing else, which is the reason it is the right dependency
//! here: `rumqttc` is the maintained full client, and it would bring its own socket, its own
//! TLS and its own reconnect loop to sit beside the ones [`Line`] already has.
//!
//! The **framing** is ours, and has to be. `VariablePacket::decode` assumes the whole packet is
//! in front of it and does not say otherwise: fed the first few bytes of a `PanelEvent` publish
//! it returns a perfectly well-formed packet on topic `"P"` with an empty payload, rather than an
//! error. On a socket that is not an edge case, it is Tuesday — so the length is read first and
//! nothing reaches the decoder until all of it has arrived.
//!
//! The **policy** is ours, because it is the same policy every other transport in this module
//! follows: when to reconnect, what to re-subscribe, when to ping, and how long to wait.
//!
//! ponytail: QoS 0 only. A publish that matters and might be lost wants QoS 1, which is a PUBACK
//! and a packet id to track — the crate has both; add it when something needs it.

use super::line::Line;
use mqtt::control::variable_header::ConnectReturnCode;
use mqtt::packet::{
    ConnectPacket, PingreqPacket, PublishPacket, QoSWithPacketIdentifier, SubscribePacket,
    VariablePacket,
};
use mqtt::{Decodable, Encodable, QualityOfService, TopicFilter, TopicName};
use std::io::Cursor;
use std::time::{Duration, Instant};

/// How often to prove we are still here. The broker drops a client that says nothing for 1.5×
/// this, and a panel that dropped us silently looks exactly like a quiet house.
const KEEPALIVE: Duration = Duration::from_secs(30);

/// One connection, and what has been asked of it.
pub struct Mqtt {
    line: Line,
    /// Kept so a reconnect asks for the same topics. A subscription is state on the broker, and
    /// the broker is the thing that just restarted.
    topics: Vec<String>,
    packet_id: u16,
    last_sent: Instant,
    buffer: Vec<u8>,
}

/// What arrived on a connection.
pub struct Message {
    pub topic: String,
    pub payload: String,
}

/// Split out from [`Mqtt::connect`] so the CONNECT it builds can be checked without a socket —
/// what a broker did with it is [`Mqtt::connect`]'s job, but what was put on the wire is this
/// function's alone.
fn connect_packet(client_id: &str, auth: Option<(&str, &str)>) -> ConnectPacket {
    let mut connect = ConnectPacket::new(client_id);
    connect.set_clean_session(true);
    connect.set_keep_alive(KEEPALIVE.as_secs() as u16);
    if let Some((username, password)) = auth {
        connect.set_user_name(Some(username.to_string()));
        connect.set_password(Some(password.to_string()));
    }
    connect
}

fn encode(packet: &impl Encodable) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    packet
        .encode(&mut out)
        .map_err(|e| format!("could not build an MQTT packet: {e}"))?;
    Ok(out)
}

impl Mqtt {
    /// Connect and wait for the acknowledgement.
    ///
    /// `client_id` matters more than it looks: a broker disconnects the existing session when a
    /// second client claims the same one, so two controllers — or one controller and the real
    /// device it is emulating — fight over the connection until somebody notices.
    ///
    /// `auth` is the manifest's fixed credentials, not a pairing secret — see
    /// [`driver_sdk::manifest::TransportDecl::username`]. `None` sends a CONNECT with neither
    /// flag set, which is what every broker before this one expected.
    pub fn connect(
        mut line: Line,
        client_id: &str,
        auth: Option<(&str, &str)>,
    ) -> Result<Mqtt, String> {
        let connect = connect_packet(client_id, auth);
        line.send(&encode(&connect)?)?;

        // The broker answers before anything else is allowed on the wire, so this is a read we
        // can afford to block on briefly. A silent socket here is a certificate the far side
        // did not accept, which is by far the most common way this fails.
        let reply = line.read_bytes_available(Duration::from_millis(2000));
        let mut cursor = Cursor::new(&reply[..]);
        match VariablePacket::decode(&mut cursor) {
            Ok(VariablePacket::ConnackPacket(ack)) => match ack.connect_return_code() {
                ConnectReturnCode::ConnectionAccepted => {}
                other => return Err(format!("the broker refused the connection: {other:?}")),
            },
            Ok(other) => return Err(format!("expected a CONNACK, got {other:?}")),
            Err(_) => {
                return Err(
                    "no CONNACK — the broker accepted the socket and then said nothing, which \
                     usually means it refused the client certificate"
                        .into(),
                );
            }
        }

        Ok(Mqtt {
            line,
            topics: Vec::new(),
            packet_id: 1,
            last_sent: Instant::now(),
            buffer: Vec::new(),
        })
    }

    fn next_id(&mut self) -> u16 {
        // Zero is not a legal packet id, so it wraps to one rather than to zero.
        self.packet_id = self.packet_id.wrapping_add(1).max(1);
        self.packet_id
    }

    pub fn subscribe(&mut self, topic: &str) -> Result<(), String> {
        let filter = TopicFilter::new(topic.to_string())
            .map_err(|e| format!("`{topic}` is not a topic filter: {e}"))?;
        if !self.topics.iter().any(|t| t == topic) {
            self.topics.push(topic.to_string());
        }
        let id = self.next_id();
        let packet = SubscribePacket::new(id, vec![(filter, QualityOfService::Level0)]);
        self.last_sent = Instant::now();
        self.line.send(&encode(&packet)?)
    }

    pub fn publish(&mut self, topic: &str, payload: &[u8]) -> Result<(), String> {
        let name = TopicName::new(topic.to_string())
            .map_err(|e| format!("`{topic}` is not a topic: {e}"))?;
        let packet = PublishPacket::new(
            name,
            QoSWithPacketIdentifier::new(QualityOfService::Level0, 0),
            payload.to_vec(),
        );
        self.last_sent = Instant::now();
        self.line.send(&encode(&packet)?)
    }

    /// Everything that has arrived, and a ping if one is due.
    pub fn poll(&mut self, wait: Duration) -> Vec<Message> {
        self.buffer
            .extend_from_slice(&self.line.read_bytes_available(wait));
        let mut out = Vec::new();

        loop {
            let Some(total) = packet_len(&self.buffer) else {
                // The length field itself is still arriving, or the stream has desynchronised
                // and will never produce one. A buffer past anything this protocol sends is the
                // second case, and is dropped rather than grown for ever.
                if self.buffer.len() > MAX_BUFFERED {
                    self.buffer.clear();
                }
                break;
            };
            if self.buffer.len() < total {
                break; // the rest of it is still on its way
            }
            let frame: Vec<u8> = self.buffer.drain(..total).collect();
            let mut cursor = Cursor::new(&frame[..]);
            let Ok(packet) = VariablePacket::decode(&mut cursor) else {
                continue; // a packet type this crate refuses; the next one is unaffected
            };

            // Only PUBLISH carries anything a driver wants. SUBACK and PINGRESP are the broker
            // agreeing with us, and there is nothing to do about either.
            if let VariablePacket::PublishPacket(publish) = packet {
                out.push(Message {
                    topic: publish.topic_name().to_string(),
                    // Lossy on purpose. Every MQTT device this controller talks to publishes
                    // JSON, and a driver that needed raw bytes would need a second delivery path
                    // all the way up to `on_event`.
                    //
                    // ponytail: text payloads only. Add a hex-encoded sibling field if something
                    // binary turns up.
                    payload: String::from_utf8_lossy(publish.payload()).into_owned(),
                });
            }
        }

        if self.last_sent.elapsed() >= KEEPALIVE {
            self.last_sent = Instant::now();
            if let Ok(ping) = encode(&PingreqPacket::new()) {
                let _ = self.line.send(&ping);
            }
        }
        out
    }

    /// The topics to ask for again after a reconnect.
    pub fn topics(&self) -> &[String] {
        &self.topics
    }
}

/// How long the packet at the front of `buffer` is, header included, once all of it is here.
///
/// `None` while the remaining-length field itself is incomplete, which happens on a real socket
/// and is not an error. Written out rather than borrowed because it is the one thing the codec
/// crate will not do: it decodes a packet, and answering "is there a whole packet yet" is the
/// question that has to be settled before it is handed one.
fn packet_len(buffer: &[u8]) -> Option<usize> {
    let mut value = 0usize;
    let mut multiplier = 1usize;
    // Four bytes at most — that is the protocol's own limit, and the fifth would mean a length
    // no MQTT packet can have.
    for index in 0..4 {
        let byte = *buffer.get(1 + index)?;
        value += (byte & 0x7f) as usize * multiplier;
        if byte & 0x80 == 0 {
            return Some(1 + index + 1 + value);
        }
        multiplier *= 128;
    }
    None
}

/// Past this, whatever is in the buffer is not a packet we are ever going to finish decoding.
/// Generous — a panel's database sync is a large message — and the point is only that a stream
/// that has desynchronised does not grow until the controller runs out of memory.
const MAX_BUFFERED: usize = 4 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    /// One buffer, several packets, arriving a byte at a time. This is what a socket does, and
    /// the failure it causes — a packet decoded from the middle of another — is silent.
    #[test]
    fn packets_are_recovered_however_the_socket_splits_them() {
        let mut wire = Vec::new();
        for (topic, payload) in [("PanelEvent", r#"{"event":"ARMING"}"#), ("iq2meid", "{}")] {
            let packet = PublishPacket::new(
                TopicName::new(topic.to_string()).unwrap(),
                QoSWithPacketIdentifier::new(QualityOfService::Level0, 0),
                payload.as_bytes().to_vec(),
            );
            packet.encode(&mut wire).unwrap();
        }

        // Decode the way `poll` does, one byte of arrival at a time.
        let mut buffer: Vec<u8> = Vec::new();
        let mut got: Vec<(String, String)> = Vec::new();
        for byte in wire {
            buffer.push(byte);
            loop {
                let Some(total) = packet_len(&buffer) else {
                    break;
                };
                if buffer.len() < total {
                    break;
                }
                let frame: Vec<u8> = buffer.drain(..total).collect();
                let mut cursor = Cursor::new(&frame[..]);
                let Ok(VariablePacket::PublishPacket(publish)) =
                    VariablePacket::decode(&mut cursor)
                else {
                    continue;
                };
                got.push((
                    publish.topic_name().to_string(),
                    String::from_utf8_lossy(publish.payload()).into_owned(),
                ));
            }
        }

        assert_eq!(
            got,
            vec![
                (
                    "PanelEvent".to_string(),
                    r#"{"event":"ARMING"}"#.to_string()
                ),
                ("iq2meid".to_string(), "{}".to_string()),
            ]
        );
        assert!(buffer.is_empty(), "nothing should be left over");
    }

    /// A payload either side of the 128-byte boundary, where the remaining-length field grows a
    /// second byte. A codec that gets this wrong works in every small test and fails in a house.
    #[test]
    fn a_long_payload_survives_the_length_boundary() {
        for size in [1usize, 127, 128, 129, 16_383, 16_384] {
            let payload = "x".repeat(size);
            let packet = PublishPacket::new(
                TopicName::new("t".to_string()).unwrap(),
                QoSWithPacketIdentifier::new(QualityOfService::Level0, 0),
                payload.clone().into_bytes(),
            );
            let mut wire = Vec::new();
            packet.encode(&mut wire).unwrap();
            let mut cursor = Cursor::new(&wire[..]);
            let VariablePacket::PublishPacket(back) = VariablePacket::decode(&mut cursor).unwrap()
            else {
                panic!("a publish should decode as one");
            };
            assert_eq!(back.payload().len(), size);
            assert_eq!(cursor.position() as usize, wire.len(), "{size} bytes");
        }
    }

    /// The reason framing did not get delegated. Handed half a packet, the codec returns a
    /// well-formed one built from whatever was there — a topic sliced out of the middle of a
    /// name, an empty payload — rather than an error. Nothing downstream could tell.
    #[test]
    fn a_half_arrived_packet_is_not_a_packet() {
        let packet = PublishPacket::new(
            TopicName::new("PanelEvent".to_string()).unwrap(),
            QoSWithPacketIdentifier::new(QualityOfService::Level0, 0),
            br#"{"event":"ARMING"}"#.to_vec(),
        );
        let mut wire = Vec::new();
        packet.encode(&mut wire).unwrap();

        let half = &wire[..wire.len() / 2];
        assert!(
            packet_len(half).is_some_and(|total| total > half.len()),
            "the length says more is coming, which is what stops the decode"
        );
        // And to show the guard is not paranoia: the codec is perfectly happy with the half,
        // handing back a packet whose payload is simply short. Whether the *topic* also comes out
        // mangled depends on where the split lands — which is the point. Nothing downstream could
        // tell this from a real message.
        let mut cursor = Cursor::new(half);
        match VariablePacket::decode(&mut cursor) {
            Ok(VariablePacket::PublishPacket(short)) => assert_ne!(
                short.payload(),
                br#"{"event":"ARMING"}"#,
                "the crate learned to refuse a short read — the framing above could go"
            ),
            Ok(other) => panic!("a truncated publish decoded as {other:?}"),
            // Also fine, and the outcome we would prefer. The guard costs nothing either way.
            Err(_) => {}
        }
    }

    /// The CONNECT is what the broker matches a session against; getting the client id wrong is
    /// two controllers taking turns to disconnect each other.
    #[test]
    fn a_connect_carries_the_client_id_and_a_keepalive() {
        let mut connect = ConnectPacket::new("juno-test");
        connect.set_clean_session(true);
        connect.set_keep_alive(30);
        let wire = encode(&connect).unwrap();
        let mut cursor = Cursor::new(&wire[..]);
        let VariablePacket::ConnectPacket(back) = VariablePacket::decode(&mut cursor).unwrap()
        else {
            panic!("a connect should decode as one");
        };
        assert_eq!(back.client_identifier(), "juno-test");
        assert_eq!(back.keep_alive(), 30);
        assert!(back.clean_session());
    }

    /// A Hisense TV's broker refuses an anonymous CONNECT outright — see
    /// `drivers/hisense`. Get the username/password flags wrong and the symptom is
    /// indistinguishable from a bad TLS handshake: the socket opens and nothing answers.
    #[test]
    fn credentials_set_both_flags_and_both_fields() {
        let connect = connect_packet("juno-test", Some(("hisenseservice", "multimqttservice")));
        let wire = encode(&connect).unwrap();
        let mut cursor = Cursor::new(&wire[..]);
        let VariablePacket::ConnectPacket(back) = VariablePacket::decode(&mut cursor).unwrap()
        else {
            panic!("a connect should decode as one");
        };
        assert_eq!(back.user_name(), Some("hisenseservice"));
        assert_eq!(back.password(), Some("multimqttservice"));
    }

    /// The common case, re-asserted after the refactor that gave both a shared builder: no
    /// auth requested must still mean no auth sent, not empty-string credentials a stricter
    /// broker could reject differently than an absent flag.
    #[test]
    fn no_auth_sets_neither_flag() {
        let connect = connect_packet("juno-test", None);
        let wire = encode(&connect).unwrap();
        let mut cursor = Cursor::new(&wire[..]);
        let VariablePacket::ConnectPacket(back) = VariablePacket::decode(&mut cursor).unwrap()
        else {
            panic!("a connect should decode as one");
        };
        assert_eq!(back.user_name(), None);
        assert_eq!(back.password(), None);
    }
}
