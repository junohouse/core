//! Real LAN discovery for the drivers that declare an mDNS service type in their manifest —
//! mostly bridges, since a bridge is the one thing worth finding automatically. Nobody should
//! have to type an IP for hardware that is already announcing itself over multicast DNS.
//!
//! A silent scan (mDNS blocked, wrong VLAN, the device just isn't there) is not an error —
//! the setup flow already knows how to fall back to asking for an address by hand.

use serde::Serialize;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub name: String,
    pub address: String,
    /// The advertised port. A Hue bridge is always 443 and a driver can assume it, but a
    /// HomeKit accessory picks its own, so dropping this would mean nothing could reach one.
    pub port: u16,
    /// The TXT record, flattened. What is in it is the service's business, not ours — HAP puts
    /// the accessory's pairing id and its "already paired" flag here, and a driver that knows
    /// what they mean can tell someone why pairing would fail *before* they try it.
    pub txt: BTreeMap<String, String>,
}

/// Browse every declared service type for a bounded window and return whatever answered.
pub fn scan(service_types: &[String], window: Duration) -> Vec<Found> {
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
        return Vec::new();
    };

    let receivers: Vec<_> = service_types
        .iter()
        .filter_map(|ty| {
            let full = if ty.ends_with(".local.") { ty.clone() } else { format!("{ty}.local.") };
            daemon.browse(&full).ok()
        })
        .collect();

    let mut found = Vec::new();
    let deadline = Instant::now() + window;
    while Instant::now() < deadline {
        for rx in &receivers {
            while let Ok(event) = rx.try_recv() {
                if let mdns_sd::ServiceEvent::ServiceResolved(info) = event
                    && let Some(addr) = info.get_addresses().iter().find(|a| a.is_ipv4())
                {
                    found.push(Found {
                        name: info.get_fullname().to_string(),
                        address: addr.to_string(),
                        port: info.get_port(),
                        txt: info
                            .get_properties()
                            .iter()
                            .map(|p| (p.key().to_string(), p.val_str().to_string()))
                            .collect(),
                    });
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    for ty in service_types {
        let full = if ty.ends_with(".local.") { ty.clone() } else { format!("{ty}.local.") };
        let _ = daemon.stop_browse(&full);
    }
    let _ = daemon.shutdown();

    found.dedup_by(|a, b| a.address == b.address);
    found
}
