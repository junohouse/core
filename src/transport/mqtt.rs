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
//! # Why it is written here rather than pulled in
//!
//! The client half of 3.1.1 is six packet types and a variable-length integer. `rumqttc` is the
//! obvious dependency and it brings an async runtime and a connection manager to do what the
//! two hundred lines below do — against a `Line` that already handles the TLS, the client
//! certificate, and the reconnect. The rest of MQTT is a broker's problem: no QoS 1 or 2 here,
//! no retained-message store, no will, no session resumption. Every device we have speaks QoS 0
//! and would not notice the difference.
//!
//! ponytail: QoS 0 only. A publish that matters and might be lost wants QoS 1, which is a PUBACK
//! and a packet id — add it when something needs it, not before.

use super::line::Line;
use std::time::{Duration, Instant};

/// How often to prove we are still here. The broker drops a client that says nothing for 1.5×
/// this, and a panel that dropped us silently looks exactly like a quiet house.
const KEEPALIVE: Duration = Duration::from_secs(30);

const CONNECT: u8 = 1;
const CONNACK: u8 = 2;
const PUBLISH: u8 = 3;
const SUBSCRIBE: u8 = 8;
const SUBACK: u8 = 9;
const PINGREQ: u8 = 12;
const PINGRESP: u8 = 13;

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

/// MQTT's variable-length integer: seven bits at a time, top bit means "more".
fn encode_len(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let mut byte = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if n == 0 {
            break;
        }
    }
}

/// Decode one from the front of `bytes`. `None` while the length itself is incomplete — which
/// happens on a real socket and is not an error.
fn decode_len(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0usize;
    let mut multiplier = 1usize;
    for (i, byte) in bytes.iter().enumerate().take(4) {
        value += (byte & 0x7f) as usize * multiplier;
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
        multiplier *= 128;
    }
    None
}

fn string(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// A packet, ready to write.
fn packet(kind: u8, flags: u8, body: Vec<u8>) -> Vec<u8> {
    let mut out = vec![(kind << 4) | flags];
    encode_len(body.len(), &mut out);
    out.extend(body);
    out
}

/// What arrived on a connection.
pub struct Message {
    pub topic: String,
    pub payload: String,
}

impl Mqtt {
    /// Connect and wait for the acknowledgement.
    ///
    /// `client_id` matters more than it looks: a broker disconnects the existing session when a
    /// second client claims the same one, so two controllers — or one controller and the real
    /// device it is emulating — fight over the connection until somebody notices.
    pub fn connect(mut line: Line, client_id: &str) -> Result<Mqtt, String> {
        let mut body = Vec::new();
        string("MQTT", &mut body);
        body.push(4); // protocol level 3.1.1
        body.push(0x02); // clean session, no will, no credentials
        body.extend_from_slice(&(KEEPALIVE.as_secs() as u16).to_be_bytes());
        string(client_id, &mut body);
        line.send(&packet(CONNECT, 0, body))?;

        // The broker answers before anything else is allowed on the wire, so this is a read we
        // can afford to block on briefly. A silent socket here is a certificate the far side
        // did not accept, which is by far the most common way this fails.
        let reply = line.read_bytes_available(Duration::from_millis(2000));
        match reply.get(0).map(|b| b >> 4) {
            Some(CONNACK) => {}
            Some(other) => return Err(format!("expected CONNACK, got packet type {other}")),
            None => {
                return Err(
                    "no CONNACK — the broker accepted the socket and then said nothing, which \
                     usually means it refused the client certificate"
                        .into(),
                );
            }
        }
        // Byte 3 is the return code. Anything but zero is a refusal with a reason worth quoting.
        if let Some(code) = reply.get(3).copied()
            && code != 0
        {
            return Err(match code {
                1 => "the broker refused this protocol version".into(),
                2 => "the broker rejected the client id".into(),
                4 => "bad username or password".into(),
                5 => "not authorised".into(),
                other => format!("the broker refused the connection (code {other})"),
            });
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
        if !self.topics.iter().any(|t| t == topic) {
            self.topics.push(topic.to_string());
        }
        let id = self.next_id();
        let mut body = Vec::new();
        body.extend_from_slice(&id.to_be_bytes());
        string(topic, &mut body);
        body.push(0); // QoS 0
        self.last_sent = Instant::now();
        // SUBSCRIBE is one of the packets that must have bit 1 set in its flags.
        self.line.send(&packet(SUBSCRIBE, 0b0010, body))
    }

    pub fn publish(&mut self, topic: &str, payload: &[u8]) -> Result<(), String> {
        let mut body = Vec::new();
        string(topic, &mut body);
        // No packet id: that field exists only at QoS 1 and above.
        body.extend_from_slice(payload);
        self.last_sent = Instant::now();
        self.line.send(&packet(PUBLISH, 0, body))
    }

    /// Everything that has arrived, and a ping if one is due.
    pub fn poll(&mut self, wait: Duration) -> Vec<Message> {
        self.buffer
            .extend_from_slice(&self.line.read_bytes_available(wait));
        let mut out = Vec::new();

        loop {
            let Some((length, header)) = decode_len(&self.buffer[1.min(self.buffer.len())..])
            else {
                break;
            };
            let total = 1 + header + length;
            if self.buffer.len() < total {
                break; // the rest of it is still on its way
            }
            let kind = self.buffer[0] >> 4;
            let body = self.buffer[1 + header..total].to_vec();
            self.buffer.drain(..total);

            // Only PUBLISH carries anything a driver wants. SUBACK and PINGRESP are the broker
            // agreeing with us, and there is nothing to do about either.
            if kind == PUBLISH
                && let Some(message) = parse_publish(&body)
            {
                out.push(message);
            }
            let _ = (SUBACK, PINGRESP);
        }

        if self.last_sent.elapsed() >= KEEPALIVE {
            self.last_sent = Instant::now();
            let _ = self.line.send(&packet(PINGREQ, 0, Vec::new()));
        }
        out
    }

    /// The topics to ask for again after a reconnect.
    pub fn topics(&self) -> &[String] {
        &self.topics
    }
}

/// Pull the topic and payload out of a QoS 0 PUBLISH body.
fn parse_publish(body: &[u8]) -> Option<Message> {
    let len = u16::from_be_bytes([*body.first()?, *body.get(1)?]) as usize;
    let topic = String::from_utf8_lossy(body.get(2..2 + len)?).into_owned();
    // Lossy on purpose. Every MQTT device this controller talks to publishes JSON, and a driver
    // that needed raw bytes would need a second delivery path all the way up to `on_event`.
    //
    // ponytail: text payloads only. Add a hex-encoded sibling field if something binary turns up.
    let payload = String::from_utf8_lossy(body.get(2 + len..)?).into_owned();
    Some(Message { topic, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The variable-length integer is where a hand-written codec goes wrong, and it goes wrong
    /// silently: a 127-byte payload works and a 128-byte one desynchronises the stream for ever.
    #[test]
    fn lengths_round_trip_across_every_boundary() {
        for n in [0usize, 1, 127, 128, 129, 16_383, 16_384, 2_097_151] {
            let mut out = Vec::new();
            encode_len(n, &mut out);
            let (decoded, used) = decode_len(&out).expect("decodes");
            assert_eq!(decoded, n, "{n} did not survive the round trip");
            assert_eq!(used, out.len());
        }
        // A length still arriving is not an error.
        assert_eq!(decode_len(&[0x80]), None);
    }

    #[test]
    fn a_publish_gives_up_its_topic_and_payload() {
        let mut body = Vec::new();
        string("PanelEvent", &mut body);
        body.extend_from_slice(br#"{"event":"ARMING"}"#);
        let message = parse_publish(&body).expect("parses");
        assert_eq!(message.topic, "PanelEvent");
        assert_eq!(message.payload, r#"{"event":"ARMING"}"#);
    }

    /// A truncated packet must return nothing rather than a topic sliced out of the middle of a
    /// payload — the failure that turns one short read into a driver acting on nonsense.
    #[test]
    fn a_half_arrived_publish_is_not_guessed_at() {
        let mut body = Vec::new();
        string("PanelEvent", &mut body);
        assert!(parse_publish(&body[..4]).is_none());
    }

    #[test]
    fn a_connect_packet_says_what_it_should() {
        let mut body = Vec::new();
        string("MQTT", &mut body);
        body.push(4);
        body.push(0x02);
        body.extend_from_slice(&30u16.to_be_bytes());
        string("juno", &mut body);
        let bytes = packet(CONNECT, 0, body);
        assert_eq!(bytes[0] >> 4, CONNECT);
        let (len, header) = decode_len(&bytes[1..]).unwrap();
        assert_eq!(bytes.len(), 1 + header + len, "the stated length must be the real one");
        assert!(bytes.windows(4).any(|w| w == b"MQTT"));
    }
}
