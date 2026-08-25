//! SDDP — the discovery protocol Control4 devices announce themselves with.
//!
//! Worth having for one reason: a great deal of AV hardware ships SDDP support because its
//! manufacturer wanted a Control4 integration, and it announces itself on any network whether
//! or not a Control4 system is listening. A projector, a receiver, or a television that is
//! silent over mDNS and SSDP will often be shouting here.
//!
//! ```text
//!   NOTIFY ALIVE SDDP/1.0
//!   From: "10.0.0.42:1902"
//!   Host: "SONY-KDL50W800B"
//!   Type: "sony:display"
//!   Primary-Proxy: "display"
//!   Proxies: "display,tv"
//!   Manufacturer: "Sony"
//!   Model: "KDL-50W800B"
//!   Driver: "sony_display_ip_kdl50w800b.c4i"
//! ```
//!
//! # Announce-driven, not search-driven
//!
//! Unlike SSDP there is no useful request/response: devices announce on a timer, and the
//! interval is minutes. A single burst of searching would find almost nothing, so this listens
//! for a window and also sends one solicitation for the devices that honour it.
//!
//! # What this is not
//!
//! It reads the identifiers a device broadcasts about itself — its make, model, and the name
//! of the driver file it expects a controller to have. Those are short factual strings the
//! device volunteers, and matching them to *our own* driver is interoperability.
//!
//! Nothing here reads, ships, derives from, or executes a Control4 driver. `Driver` is treated
//! as an opaque label to match against, exactly like a model number.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// SDDP shares the SSDP multicast group and uses its own port.
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const PORT: u16 = 1902;

/// One device's announcement. Defined in the SDK, because a driver matches against it.
pub use driver_sdk::sddp::Found;

/// Listen for announcements, and solicit the devices that answer solicitations.
///
/// `window` is a real wait: announcements arrive when the device chooses. Three seconds finds
/// the ones that answer a search and whatever happened to be announcing; longer finds more.
pub fn scan(window: Duration) -> Vec<Found> {
    // Bind the SDDP port so multicast announcements arrive at all. Sharing the port matters —
    // on a controller that is also running something else that listens, refusing to share
    // would mean neither of them hears anything.
    let socket = match bind_shared() {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    if socket
        .join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED)
        .is_err()
    {
        return Vec::new();
    }
    socket
        .set_read_timeout(Some(Duration::from_millis(300)))
        .ok();

    // Ask, for the devices that honour it. Failing to send is not fatal: the point of this
    // module is that devices announce whether or not anyone asked.
    if let Some(from) = outbound_address() {
        // Strict SDDP devices (including security panels) follow Control4's original request
        // shape: `From` and `Tran` are required, and the response is unicast to `From`. `Host`
        // is also sent for devices following the widely deployed observed variant. The socket
        // is bound to the advertised port, so either interpretation answers the listener below.
        let search = search_request(from, window);
        let _ = socket.send_to(search.as_bytes(), (GROUP, PORT));
    }

    let mut found: Vec<Found> = Vec::new();
    let deadline = Instant::now() + window;
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        let Ok((n, from)) = socket.recv_from(&mut buf) else {
            continue;
        };
        let text = String::from_utf8_lossy(&buf[..n]);
        // A device going away says so; offering it would be worse than not listing it.
        if text.contains("OFFLINE") {
            continue;
        }
        if let Some(mut f) = parse(&text) {
            if f.address.is_empty() {
                f.address = from.ip().to_string();
            }
            if !found.iter().any(|e| e.address == f.address && e.ty == f.ty) {
                found.push(f);
            }
        }
    }

    let _ = socket.leave_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED);
    found
}

/// Which LAN address the route to the SDDP multicast group uses.
///
/// A socket bound to `0.0.0.0:1902` cannot say this. A throwaway connected UDP socket performs
/// no network exchange, but lets the kernel choose the same interface the real send will use.
fn outbound_address() -> Option<SocketAddr> {
    let route = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    route.connect((GROUP, PORT)).ok()?;
    let address = route.local_addr().ok()?;
    Some(SocketAddr::new(address.ip(), PORT))
}

fn search_request(from: SocketAddr, window: Duration) -> String {
    let timeout = window.as_secs().max(1);
    format!(
        "SEARCH * SDDP/1.0\r\nFrom: \"{from}\"\r\nHost: \"{from}\"\r\nTran: 1\r\nTimeout: {timeout}\r\n\r\n"
    )
}

/// Bind with address reuse, so this coexists with anything else on the SDDP port.
fn bind_shared() -> std::io::Result<UdpSocket> {
    use std::os::fd::{AsRawFd, FromRawFd};

    // std has no SO_REUSEADDR, and a plain bind on a multicast port fails the moment anything
    // else on the machine is listening — which on a controller is the normal case.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // Every socket std makes is close-on-exec; one made by hand is not, and this one is
        // made by hand for the reuse flags below. Without it, anything spawned while a scan is
        // open inherits the port — and on macOS a scan spawns `dns-sd` browsers by the dozen.
        // A controller that was stopped mid-scan left them orphaned and holding the SDDP port
        // for as long as the machine stayed up: 58 of them here. That is not merely untidy.
        // A reply to a SEARCH is unicast, and a unicast datagram goes to exactly one socket in
        // an `SO_REUSEPORT` group — so the answers went to a `dns-sd` that will never read
        // them, and discovery found nothing while the device was plainly answering.
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        let socket = UdpSocket::from_raw_fd(fd);
        let on: libc::c_int = 1;
        for opt in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                opt,
                std::ptr::addr_of!(on).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
        // Zeroed and filled rather than written out field by field: `sockaddr_in` has a
        // `sin_len` on the BSDs and not on Linux, so naming every field builds on one and not
        // the other.
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_port = PORT.to_be();
        addr.sin_addr = libc::in_addr {
            s_addr: libc::INADDR_ANY.to_be(),
        };
        if libc::bind(
            socket.as_raw_fd(),
            std::ptr::addr_of!(addr).cast(),
            size_of::<libc::sockaddr_in>() as libc::socklen_t,
        ) < 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(socket)
    }
}

/// Pull an announcement apart. Values are quoted by convention and not always in practice, so
/// the quotes come off either way.
fn parse(text: &str) -> Option<Found> {
    let mut lines = text.lines();
    let first = lines.next()?;
    if !first.contains("SDDP/") {
        return None;
    }
    // Our own solicitation comes straight back at us through multicast loopback, and it is
    // well-formed SDDP — so without this the controller lists itself as a device, wearing the
    // multicast group as its name.
    if first.starts_with("SEARCH") {
        return None;
    }

    let mut f = Found::default();
    for line in lines {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"').to_string();
        if value.is_empty() {
            continue;
        }
        match key.as_str() {
            // `From` is host:port; the port is SDDP's, not the device's control port, so it
            // would be misleading to keep.
            "from" => f.address = value.split(':').next().unwrap_or(&value).to_string(),
            "host" => f.host = value,
            "type" => f.ty = value,
            "primary-proxy" => f.primary_proxy = value,
            "manufacturer" => f.manufacturer = value,
            "model" => f.model = value,
            "driver" => f.driver = value,
            _ => {
                f.extra.insert(key, value);
            }
        }
    }
    (!f.ty.is_empty() || !f.driver.is_empty() || !f.host.is_empty()).then_some(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_announcement_is_pulled_apart_quoted_or_not() {
        let msg = "NOTIFY ALIVE SDDP/1.0\r\n\
                   From: \"10.0.0.42:1902\"\r\n\
                   Host: \"SONY-KDL50W800B\"\r\n\
                   Type: \"sony:display\"\r\n\
                   Primary-Proxy: \"display\"\r\n\
                   Manufacturer: Sony\r\n\
                   Model: \"KDL-50W800B\"\r\n\
                   Driver: \"sony_display_ip_kdl50w800b.c4i\"\r\n\
                   Config-URL: \"http://10.0.0.42\"\r\n";
        let f = parse(msg).expect("parses");

        // The port belongs to SDDP, not to whatever a driver will talk to.
        assert_eq!(f.address, "10.0.0.42");
        assert_eq!(f.ty, "sony:display");
        assert_eq!(
            f.manufacturer, "Sony",
            "unquoted values are normal in the wild"
        );
        assert_eq!(f.driver, "sony_display_ip_kdl50w800b.c4i");
        // Unrecognized headers are kept rather than dropped: the field set is a vendor's to
        // change, and a driver author may need to match on something we have not heard of.
        assert_eq!(
            f.extra.get("config-url").map(String::as_str),
            Some("http://10.0.0.42")
        );
    }

    /// The controller's own solicitation is valid SDDP and arrives back through multicast
    /// loopback. Listing it would mean every controller reporting itself as a device.
    #[test]
    fn our_own_search_is_not_a_device() {
        let echo = search_request("192.168.1.10:1902".parse().unwrap(), Duration::from_secs(4));
        assert!(parse(&echo).is_none());
    }

    #[test]
    fn a_search_names_the_unicast_reply_address_and_transaction() {
        let request = search_request("192.168.1.10:1902".parse().unwrap(), Duration::from_secs(4));
        assert!(request.starts_with("SEARCH * SDDP/1.0\r\n"));
        assert!(request.contains("From: \"192.168.1.10:1902\"\r\n"));
        assert!(request.contains("Tran: 1\r\n"));
        assert!(request.ends_with("\r\n\r\n"));
    }

    /// A hand-made socket is not close-on-exec unless it is made so, and this one has to be
    /// hand-made for its reuse flags. Inherited, it outlives the scan inside whatever the scan
    /// spawned — and then swallows the unicast replies the next scan is waiting for.
    #[test]
    fn the_port_is_not_inherited_by_whatever_a_scan_spawns() {
        use std::os::fd::AsRawFd;
        let socket = bind_shared().expect("the SDDP port binds");
        let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFD) };
        assert!(
            flags & libc::FD_CLOEXEC != 0,
            "the SDDP socket would be inherited by every child a scan spawns"
        );
    }

    #[test]
    fn anything_that_is_not_sddp_is_ignored() {
        assert!(parse("HTTP/1.1 200 OK\r\nST: roku:ecp\r\n").is_none());
        assert!(parse("").is_none());
        // Well-formed but carrying nothing to identify a device by.
        assert!(parse("NOTIFY ALIVE SDDP/1.0\r\nMax-Age: 1800\r\n").is_none());
    }
}
