//! SDDP — the discovery protocol Control4 devices announce themselves with.
//!
//! Worth having for one reason: a great deal of AV hardware ships SDDP support because its
//! manufacturer wanted a Control4 integration, and it announces itself on any network whether
//! or not a Control4 system is listening. A projector, a receiver, or a television that is
//! silent over mDNS and SSDP will often be shouting here.
//!
//! The protocol itself — sockets, the `SEARCH`, parsing — is the [`sddp`] crate. All that is
//! here is turning what it heard into the [`Found`] that drivers match against.
//!
//! # What this is not
//!
//! It reads the identifiers a device broadcasts about itself — its make, model, and the name
//! of the driver file it expects a controller to have. Those are short factual strings the
//! device volunteers, and matching them to *our own* driver is interoperability.
//!
//! Nothing here reads, ships, derives from, or executes a Control4 driver. `Driver` is treated
//! as an opaque label to match against, exactly like a model number.

use std::time::Duration;

/// One device's announcement. Defined in the SDK, because a driver matches against it.
pub use driver_sdk::sddp::Found;

/// Listen for announcements, and solicit the devices that answer solicitations.
///
/// `window` is a real wait: announcements arrive when the device chooses. Three seconds finds
/// the ones that answer a search and whatever happened to be announcing; longer finds more.
///
/// Blocks. A network that cannot be searched yields nothing, and a line in the log saying why.
///
/// One gap: the crate's `SEARCH` names port 1902 in `From`, and some devices (a Denon AVR
/// here) reply there rather than to the port the search came from. If another program on this
/// machine also holds 1902, the kernel may hand it that reply, and the device is missed until
/// it next announces.
pub fn scan(window: Duration) -> Vec<Found> {
    // On its own thread, because the crate is async and a caller may already be inside a
    // runtime, where blocking on a second one panics.
    let search = move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(sddp::Discovery::new().timeout(window).discover())
    };
    match std::thread::spawn(search).join() {
        Ok(Ok(devices)) => devices.into_iter().map(found).collect(),
        Ok(Err(e)) => {
            tracing::warn!("SDDP scan: {e}");
            Vec::new()
        }
        Err(_) => Vec::new(),
    }
}

fn found(device: sddp::Device) -> Found {
    // The headers with a field of their own, plus `From`, which is where `address` came from.
    const NAMED: [&str; 7] = [
        "from",
        "host",
        "type",
        "primary-proxy",
        "manufacturer",
        "model",
        "driver",
    ];
    Found {
        address: device.address.to_string(),
        host: device.host,
        ty: device.device_type,
        primary_proxy: device.primary_proxy.unwrap_or_default(),
        manufacturer: device.manufacturer.unwrap_or_default(),
        model: device.model.unwrap_or_default(),
        driver: device.driver.unwrap_or_default(),
        extra: device
            .headers
            .iter()
            .map(|h| (h.name().to_ascii_lowercase(), h.value().to_string()))
            .filter(|(name, value)| !value.is_empty() && !NAMED.contains(&name.as_str()))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `scan` is called from plain threads and from inside the API's runtime alike.
    #[tokio::test]
    async fn a_caller_inside_a_runtime_can_scan() {
        scan(Duration::ZERO);
    }

    /// Manifest rules and the survey read these fields by name, so what lands where is the
    /// contract.
    #[test]
    fn a_device_is_projected_onto_what_drivers_match() {
        let message: sddp::Message = "NOTIFY ALIVE SDDP/1.0\r\n\
             From: \"10.0.0.42:1902\"\r\n\
             Host: \"SONY-KDL50W800B\"\r\n\
             Type: \"sony:display\"\r\n\
             Primary-Proxy: \"display\"\r\n\
             Manufacturer: Sony\r\n\
             Model: \"KDL-50W800B\"\r\n\
             Driver: \"sony_display_ip_kdl50w800b.c4i\"\r\n\
             Config-URL: \"http://10.0.0.42\"\r\n"
            .parse()
            .unwrap();
        let f = found(sddp::Device::from_message(&message, None).unwrap());

        // The port belongs to SDDP, not to whatever a driver will talk to.
        assert_eq!(f.address, "10.0.0.42");
        assert_eq!(f.host, "SONY-KDL50W800B");
        assert_eq!(f.ty, "sony:display");
        assert_eq!(f.primary_proxy, "display");
        assert_eq!(f.manufacturer, "Sony");
        assert_eq!(f.model, "KDL-50W800B");
        assert_eq!(f.driver, "sony_display_ip_kdl50w800b.c4i");
        // Unrecognized headers are kept: a driver author may need to match on something we
        // have not heard of.
        assert_eq!(
            f.extra,
            [("config-url".to_string(), "http://10.0.0.42".to_string())].into()
        );
    }
}
