//! What claims a thing somebody just found.
//!
//! The catalog is not the only thing that knows what a driver can drive. A house whose registry
//! is unreachable — no internet, or `driver.juno.house` serving something that is not an index —
//! has an empty catalog, and every sighting used to come back "No certified driver claims this
//! yet" with the driver for it installed and running. A sideloaded driver never appears in a
//! catalog at all, so it could never claim anything.

use driver_sdk::catalog::Index;
use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;

/// A driver that says it finds itself over mDNS.
const LISTENS: &str = r#"
[driver]
id = "test.finder"
name = "Finder (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[discovery]
mdns = ["_test-finder._tcp"]
"#;

struct Nothing;
impl driver_sdk::host::DriverModule for Nothing {
    fn on_command(
        &self,
        _i: &mut driver_sdk::host::Instance,
        _p: driver_sdk::LocalId,
        _c: &str,
        _a: &driver_sdk::host::Args,
    ) -> Vec<driver_sdk::host::HostCall> {
        Vec::new()
    }
}

fn rt() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let m = junod::driver::manifest::Manifest::parse(LISTENS).expect("parses");
    rt.load_driver(m, std::sync::Arc::new(Nothing))
        .expect("loads");
    rt
}

/// The registry is empty — the offline case — and the driver is installed. It still claims it.
#[test]
fn an_installed_driver_claims_what_it_declared_with_no_catalog() {
    let rt = rt();
    let empty =
        Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog — the offline case");

    let raw = junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: "thing._test-finder._tcp.local.".into(),
            service: "_test-finder._tcp".into(),
            address: "192.168.1.50".into(),
            port: 1234,
            txt: Default::default(),
        }],
        ..Default::default()
    };

    let seen = rt.describe_scan(&empty, raw);
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].installed.as_deref(),
        Some("test.finder"),
        "the installed driver that declared this service should claim it",
    );
}

/// A driver found by a broadcast rather than by an announcement.
const BROADCASTS: &str = r#"
[driver]
id = "test.broadcast"
name = "Broadcast (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[[discovery.udp]]
port = 20002
send_hex = "02 00 00 01"
expect = "mgt_encrypt_schm"
"#;

/// The whole declarative path for hardware that announces nothing: what core broadcasts comes
/// off a manifest, and what claims the answer is that manifest's own rule.
///
/// Both halves in one test, because either alone passes while the feature does not work — a
/// query that goes out and matches nothing finds no more than a query that never goes out.
#[test]
fn a_broadcast_is_asked_for_by_a_manifest_and_its_answer_claimed_by_one() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let m = junod::driver::manifest::Manifest::parse(BROADCASTS).expect("parses");
    rt.load_driver(m, std::sync::Arc::new(Nothing))
        .expect("loads");
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("the offline case");

    // What core will put on the wire, decoded from the manifest's hex.
    let (_, _, _, udp) = rt.survey_targets(&empty);
    assert_eq!(udp.len(), 1, "the manifest's query has to be asked");
    assert_eq!(udp[0].port, 20002);
    assert_eq!(udp[0].payload, vec![0x02, 0x00, 0x00, 0x01]);

    // And what comes back is claimed by the driver whose rule it satisfies.
    let raw = junod::discovery::survey::RawScan {
        udp: vec![driver_sdk::udp::Found {
            address: "192.168.1.60".into(),
            port: 20002,
            // A vendor header before the JSON is normal for this protocol. The useful fields
            // still need to become structured announcement data and a readable fallback name.
            reply: b"\x02\x00@o{\"result\":{\"device_model\":\"S500D\",\"mac\":\"58-D8-12-2E-3F-40\",\"mgt_encrypt_schm\":{\"encrypt_type\":\"KLAP\"}}}".to_vec(),
        }],
        ..Default::default()
    };
    let seen = rt.describe_scan(&empty, raw);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].installed.as_deref(), Some("test.broadcast"));
    assert_eq!(seen[0].via, "udp");
    assert_eq!(
        seen[0].name, "Test 2E:3F:40",
        "a nameless switch is still distinguishable from the identical one beside it"
    );
    assert_eq!(
        seen[0].announced.get("mac").map(String::as_str),
        Some("58-D8-12-2E-3F-40")
    );
    // The reply reaches the row, so somebody looking at an unclaimed one can read what the
    // device said about itself rather than running a packet capture.
    assert!(
        seen[0]
            .announced
            .get("reply")
            .is_some_and(|r| r.contains("S500D")),
        "what the device said has to be shown: {:?}",
        seen[0].announced
    );
}

#[test]
fn a_registry_claimed_broadcast_uses_the_manufacturer_and_mac_before_install() {
    let rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let index = Index::parse(
        r#"{"schema":1,"drivers":[
            {"id":"tapo.account","name":"TP-Link Account","manufacturer":"TP-Link",
             "repo":"junohouse/tapo","discovery":{"udp":[
               {"port":20002,"send_hex":"02000001","expect":"mgt_encrypt_schm"}
             ]},"versions":[
               {"version":"1.0.0","core":"","url":"https://x/tapo.junodrv","sha256":"a","size":1}
             ]}
        ]}"#,
    )
    .expect("catalog parses");
    let found = rt.describe_scan(
        &index,
        junod::discovery::survey::RawScan {
            udp: vec![driver_sdk::udp::Found {
                address: "192.168.1.158".into(),
                port: 20002,
                reply: br#"{"result":{"mac":"58-D8-12-2E-3F-40","mgt_encrypt_schm":{}}}"#.to_vec(),
            }],
            ..Default::default()
        },
    );
    assert_eq!(found[0].name, "TP-Link 2E:3F:40");
    assert_eq!(found[0].candidates[0].driver_id, "tapo.account");
}

#[test]
fn a_local_manifest_replaces_the_public_discovery_for_the_same_driver() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(BROADCASTS).expect("parses"),
        std::sync::Arc::new(Nothing),
    )
    .expect("loads");
    let index = Index::parse(
        r#"{"schema":1,"drivers":[
            {"id":"test.broadcast","name":"Published Broadcast","manufacturer":"Old Vendor",
             "repo":"junohouse/test","discovery":{"udp":[
               {"port":20002,"send_hex":"ffffffff","expect":"public_rule"}
             ]},"versions":[
               {"version":"1.0.0","core":"","url":"https://x/test.junodrv","sha256":"a","size":1}
             ]}
        ]}"#,
    )
    .expect("catalog parses");
    let (_, _, _, wants) = rt.survey_targets(&index);
    assert_eq!(wants.len(), 1);
    assert_eq!(wants[0].payload, vec![0x02, 0x00, 0x00, 0x01]);

    let seen = rt.describe_scan(
        &index,
        junod::discovery::survey::RawScan {
            udp: vec![driver_sdk::udp::Found {
                address: "192.168.1.62".into(),
                port: 20002,
                reply: br#"{"result":{"public_rule":true}}"#.to_vec(),
            }],
            ..Default::default()
        },
    );
    assert_eq!(seen[0].installed, None);
    assert!(seen[0].candidates.is_empty());
}

/// A bridge whose children are what answer the network — `[discovery] adopt_as`.
const INVISIBLE_BRIDGE: &str = r#"
[driver]
id = "test.account"
name = "Account (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true
capabilities = { child_driver = "test.child" }

[discovery]
adopt_as = "test.child"

[[discovery.udp]]
port = 20002
send_hex = "02 00 00 01"
expect = "mine"
"#;

const CHILD: &str = r#"
[driver]
id = "test.child"
name = "Child (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"
parent = "test.account"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true }

# What tells one of these apart from another. Core matches an offer against the project on the
# properties the *child's* manifest declares — see `Runtime::already_adopted` — so a child with
# none can never be recognised as already adopted, deliberately: claiming it had been, on no
# evidence, would silently hide a device somebody is waiting for.
[[property]]
name = "Address"
type = "string"
required = true
"#;

/// One sighting, two answers, depending on whether the bridge exists yet.
///
/// This is the whole point of `adopt_as`: what answers the broadcast is a child, but nothing
/// can be added behind a bridge nobody has set up — so the first answer is "install and sign
/// in to the bridge", and only afterwards does the same find become "add this light".
#[test]
fn what_answers_for_an_invisible_bridge_is_offered_as_the_bridge_until_one_exists() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    for src in [INVISIBLE_BRIDGE, CHILD] {
        let m = junod::driver::manifest::Manifest::parse(src).expect("parses");
        rt.load_driver(m, std::sync::Arc::new(Nothing))
            .expect("loads");
    }
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("the offline case");

    let found = || junod::discovery::survey::RawScan {
        udp: vec![driver_sdk::udp::Found {
            address: "192.168.1.70".into(),
            port: 20002,
            reply: b"{\"result\":{\"mine\":true}}".to_vec(),
        }],
        ..Default::default()
    };

    // No account yet. The find is the bridge's, because that is the only thing that can be
    // done with it.
    let seen = rt.describe_scan(&empty, found());
    assert_eq!(seen[0].installed.as_deref(), Some("test.account"));

    // Sign in. The same reply now means "there is a light here".
    rt.add_device("test.account", "TP-Link Account")
        .expect("adds");
    let seen = rt.describe_scan(&empty, found());
    assert_eq!(
        seen[0].installed.as_deref(),
        Some("test.child"),
        "once the bridge exists, discovery finds the things behind it"
    );
}

#[test]
fn a_discovered_child_inherits_its_single_parents_setup_seed() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    for src in [INVISIBLE_BRIDGE, CHILD] {
        rt.load_driver(
            junod::driver::manifest::Manifest::parse(src).expect("parses"),
            std::sync::Arc::new(Nothing),
        )
        .expect("loads");
    }
    let account = rt.add_device("test.account", "Account").expect("adds");
    rt.set_property(account, "Email", serde_json::json!("person@example.com"));
    rt.set_property(account, "Password", serde_json::json!("secret"));
    let seed = junod::discovery::start_seed_with(
        &rt,
        "test.child",
        serde_json::json!({ "chosen_address": "192.168.1.70" }),
    );
    assert_eq!(seed["chosen_address"], "192.168.1.70");
    assert_eq!(seed["parent"], account);
    assert_eq!(seed["Email"], "person@example.com");
    assert_eq!(seed["Password"], "secret");
}

/// A bridge that answers *as itself* keeps its own find, so adopting one does not turn every
/// later sighting of it into an offer to add a bulb at the bridge's own address.
#[test]
fn a_bridge_that_answers_for_itself_is_unaffected() {
    let rt = rt();
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("the offline case");
    let raw = junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: "thing._test-finder._tcp.local.".into(),
            service: "_test-finder._tcp".into(),
            address: "192.168.1.50".into(),
            port: 1234,
            txt: Default::default(),
        }],
        ..Default::default()
    };
    let seen = rt.describe_scan(&empty, raw);
    assert_eq!(seen[0].installed.as_deref(), Some("test.finder"));
}

/// A bridge that reports what it can see, on every bind — the real shape of the second stage.
struct Offering(std::sync::Mutex<Vec<driver_sdk::Candidate>>);

impl driver_sdk::host::DriverModule for Offering {
    fn on_command(
        &self,
        _i: &mut driver_sdk::host::Instance,
        _p: driver_sdk::LocalId,
        _c: &str,
        _a: &driver_sdk::host::Args,
    ) -> Vec<driver_sdk::host::HostCall> {
        Vec::new()
    }

    fn on_bind(&self, _i: &mut driver_sdk::host::Instance) -> Vec<driver_sdk::host::HostCall> {
        vec![driver_sdk::host::HostCall::Offers {
            devices: self.0.lock().unwrap().clone(),
        }]
    }
}

fn offered(address: &str, label: &str) -> driver_sdk::Candidate {
    driver_sdk::Candidate {
        label: label.into(),
        driver_id: "test.child".into(),
        properties: [("Address".to_string(), serde_json::json!(address))]
            .into_iter()
            .collect(),
        ..Default::default()
    }
}

/// The second stage of discovery: what a driver can see once its bridge is set up.
///
/// Nothing on a network will ever announce a bulb that was paired in the Hue app — the bulb has
/// no network. The bridge's driver is the only thing that knows, so it says so, and what it
/// reports has to reach the same list as everything heard on the wire.
#[test]
fn what_a_driver_reports_it_can_see_becomes_a_find_and_stops_being_one_when_taken() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let seeing = std::sync::Arc::new(Offering(std::sync::Mutex::new(vec![
        offered("10.0.0.4", "Hall"),
        offered("10.0.0.5", "Landing"),
    ])));
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(INVISIBLE_BRIDGE).expect("parses"),
        seeing.clone(),
    )
    .expect("loads");
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(CHILD).expect("parses"),
        std::sync::Arc::new(Nothing),
    )
    .expect("loads");

    // Adopting the bridge binds it, and binding is when it says what it can see.
    let bridge = rt.add_device("test.account", "Account").expect("adds");
    rt.bind_device(bridge).expect("binds");

    let names = |rt: &Runtime| {
        rt.offered_devices()
            .into_iter()
            .map(|(_, c)| c.label.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&rt), vec!["Hall", "Landing"]);

    // Adopt one. It stops being offered immediately — filtered on the way out, so it does not
    // wait for the bridge to notice and report again.
    let adopted = rt
        .adopt_under(
            &offered("10.0.0.4", "Hall"),
            "test.child",
            None,
            None,
            Some(bridge),
        )
        .expect("adopts under the bridge");
    assert_eq!(
        rt.project.device(adopted.device).and_then(|d| d.parent),
        Some(bridge),
        "a reported child belongs behind the bridge that reported it"
    );
    assert_eq!(
        names(&rt),
        vec!["Landing"],
        "what was taken is no longer on offer"
    );

    // A snapshot replaces. A bulb unpaired at the hub stops appearing, which a merge of deltas
    // would never have noticed.
    seeing.0.lock().unwrap().clear();
    rt.bind_device(bridge).expect("binds again");
    assert!(
        rt.offered_devices().is_empty(),
        "an empty snapshot means nothing is left"
    );
}

/// A reply on the right port that is somebody else's is not this driver's find.
#[test]
fn a_broadcast_answered_by_the_wrong_vendor_is_not_claimed() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let m = junod::driver::manifest::Manifest::parse(BROADCASTS).expect("parses");
    rt.load_driver(m, std::sync::Arc::new(Nothing))
        .expect("loads");
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("the offline case");

    let raw = junod::discovery::survey::RawScan {
        udp: vec![driver_sdk::udp::Found {
            address: "192.168.1.61".into(),
            port: 20002,
            // One broadcast on a vendor's discovery port is answered by every device that
            // vendor ever sold, and they do not take the same driver.
            reply: br#"{"system":{"get_sysinfo":{"model":"HS100"}}}"#.to_vec(),
        }],
        ..Default::default()
    };
    let seen = rt.describe_scan(&empty, raw);
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].installed, None,
        "the port is not the claim; the reply is"
    );
}

/// And something nobody declared is still unclaimed — the fix must not claim everything.
#[test]
fn a_service_no_installed_driver_declared_is_not_claimed() {
    let rt = rt();
    let empty =
        Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog — the offline case");

    let raw = junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: "other._someone-else._tcp.local.".into(),
            service: "_someone-else._tcp".into(),
            address: "192.168.1.51".into(),
            port: 80,
            txt: Default::default(),
        }],
        ..Default::default()
    };

    let seen = rt.describe_scan(&empty, raw);
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].installed, None,
        "nothing declared this, so nothing claims it"
    );
}

/// The bell must ring for a bridge, once, and never for a laptop.
///
/// Both halves matter: the scan repeats every couple of minutes forever, so a notification
/// that fires per scan fires thousands of times a week, and a notification for every
/// `_companion-link` on the network is one nobody reads by the time the bridge arrives.
#[test]
fn only_new_and_actionable_sightings_are_announced() {
    use junod::discovery::survey::{Sighting, SurveyCache};

    let sighting = |address: &str, installed: Option<&str>| Sighting {
        name: address.to_string(),
        address: address.to_string(),
        via: "mdns".into(),
        service: "_test-finder._tcp".into(),
        port: 0,
        installed: installed.map(str::to_string),
        candidates: Vec::new(),
        announced: Default::default(),
        reply: Vec::new(),
        ..Default::default()
    };

    let found = vec![
        sighting("192.168.1.50", Some("test.finder")),
        // Something answered and nothing claims it. A row on the pane; not a sentence.
        sighting("192.168.1.51", None),
    ];

    let mut cache = SurveyCache::default();
    let first = cache.newly_actionable(&found, &Default::default());
    assert_eq!(
        first.iter().map(|s| s.address.as_str()).collect::<Vec<_>>(),
        ["192.168.1.50"],
        "the one something can drive, and only that one",
    );

    assert!(
        cache
            .newly_actionable(&found, &Default::default())
            .is_empty(),
        "the next scan finds the same bridge and must say nothing",
    );
}

/// A Hue bridge advertises `_hap._tcp` beside its own `_hue._tcp`, so the meta-query finds it
/// twice. One device is one row, and the row that survives has to be the one with a button on
/// it — otherwise a bridge whose driver is installed is listed as an unclaimed HomeKit
/// accessory and the Add button is nowhere.
#[test]
fn a_device_answering_under_two_service_types_collapses_to_the_actionable_row() {
    let rt = rt();
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog");

    let at = |service: &str, instance: &str| junod::discovery::mdns::Found {
        name: format!("{instance}.{service}.local."),
        service: service.into(),
        address: "192.168.1.174".into(),
        port: 443,
        txt: Default::default(),
    };

    let raw = junod::discovery::survey::RawScan {
        // `_hap` sorts before `_test-finder`, so without the ranking this is the row that wins.
        mdns: vec![
            at("_hap._tcp", "Philips Hue HomeKit"),
            at("_test-finder._tcp", "Hue Bridge - 6010C6"),
        ],
        ..Default::default()
    };

    let seen = rt.describe_scan(&empty, raw);
    assert_eq!(seen.len(), 1, "one bridge, one row");
    assert_eq!(seen[0].installed.as_deref(), Some("test.finder"));
    assert_eq!(
        seen[0].name, "Hue Bridge - 6010C6",
        "the name its owner gave it, not the mDNS fullname",
    );
}

/// A device that misses one listening window must not vanish from the pane.
///
/// One four-second scan is a sample, not a census. Before this was a merge, a responder that
/// happened to be busy dropped out of the list and came back two minutes later, taking a
/// revision bump with it in both directions.
#[test]
fn a_device_that_misses_one_window_stays_listed() {
    use junod::discovery::survey::{Sighting, SurveyCache};

    let sighting = |address: &str| Sighting {
        name: address.to_string(),
        address: address.to_string(),
        via: "mdns".into(),
        service: "_hue._tcp".into(),
        port: 443,
        installed: Some("signify.hue.bridge".into()),
        candidates: Vec::new(),
        announced: Default::default(),
        reply: Vec::new(),
        ..Default::default()
    };

    let mut cache = SurveyCache::default();
    assert!(
        cache.merge(vec![sighting("192.168.1.174")]),
        "a first sighting is a change"
    );
    assert!(
        !cache.merge(vec![sighting("192.168.1.174")]),
        "the same bridge again is not news, and must not wake every screen in the house",
    );

    // The bridge was busy this window. It answered ninety seconds ago; it has not gone.
    assert!(
        !cache.merge(Vec::new()),
        "one silent window changes nothing"
    );
    assert_eq!(
        cache
            .found
            .iter()
            .map(|s| s.address.as_str())
            .collect::<Vec<_>>(),
        ["192.168.1.174"],
        "still listed, so Install is still there to press",
    );
}

/// Removing a driver changes the meaning of a row that is still answering.
///
/// The survey cache deliberately carries claims across incomplete listening windows, but an
/// explicit registry candidate is not an incomplete answer: `describe_scan` only emits one
/// when the matching driver is absent from the live runtime. Keeping the old installed claim
/// made the configurator skip installation, then fail with "is not installed on this
/// controller" for every device whose package had just been removed.
#[test]
fn an_uninstalled_driver_becomes_the_catalogs_newest_offer() {
    use junod::discovery::survey::SurveyCache;

    let index = Index::parse(
        r#"{"schema":1,"drivers":[
            {"id":"test.finder","name":"Finder (test)","manufacturer":"Test",
             "repo":"junohouse/test-finder","discovery":{"mdns":["_test-finder._tcp"]},
             "versions":[
               {"version":"2.0.0","core":"","url":"https://x/test-finder-2.junodrv","sha256":"b","size":2},
               {"version":"1.0.0","core":"","url":"https://x/test-finder-1.junodrv","sha256":"a","size":1}
             ]}
        ]}"#,
    )
    .expect("the registry catalog parses");
    let heard = || junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: "thing._test-finder._tcp.local.".into(),
            service: "_test-finder._tcp".into(),
            address: "192.168.1.50".into(),
            port: 1234,
            txt: Default::default(),
        }],
        ..Default::default()
    };

    let mut rt = rt();
    let mut cache = SurveyCache::default();
    cache.merge(rt.describe_scan(&index, heard()));
    assert_eq!(
        cache.found[0].installed.as_deref(),
        Some("test.finder"),
        "the loaded driver owns the first sighting",
    );
    assert!(cache.found[0].candidates.is_empty());
    // A claim learned through another service, or an older catalog window, can sit beside the
    // installed mark. It must not come back behind the current offer when this driver is
    // removed — one row must not advertise two releases of the same package.
    cache.found[0]
        .candidates
        .push(junod::discovery::survey::Candidate {
            driver_id: "test.finder".into(),
            name: "Finder (test)".into(),
            manufacturer: "Test".into(),
            version: "1.0.0".into(),
            repo: "junohouse/test-finder".into(),
            size: 1,
        });

    rt.remove_driver("test.finder")
        .expect("the unused driver can be uninstalled");
    cache.merge(rt.describe_scan(&index, heard()));

    let row = &cache.found[0];
    assert_eq!(
        row.installed, None,
        "a fresh catalog offer must clear the cached installed claim",
    );
    assert_eq!(row.candidates.len(), 1, "one matching driver is offered");
    assert_eq!(row.candidates[0].driver_id, "test.finder");
    assert_eq!(
        row.candidates[0].version, "2.0.0",
        "Discovery offers the newest compatible release, independent of catalog order",
    );
}

/// A different driver's offer is not evidence that the installed one disappeared.
///
/// Televisions commonly answer several services in different listening windows. One can be
/// claimed by the installed integration while another resembles a different product. The
/// cache must retain the installed claim unless the registry is offering that same driver id.
#[test]
fn another_drivers_offer_does_not_erase_an_installed_claim() {
    use junod::discovery::survey::SurveyCache;

    let index = Index::parse(
        r#"{"schema":1,"drivers":[
            {"id":"test.other","name":"Other (test)","manufacturer":"Test",
             "repo":"junohouse/test-other","discovery":{"mdns":["_test-other._tcp"]},
             "versions":[
               {"version":"1.0.0","core":"","url":"https://x/test-other.junodrv","sha256":"a","size":1}
             ]}
        ]}"#,
    )
    .expect("the registry catalog parses");
    let heard = |service: &str| junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: format!("thing.{service}.local."),
            service: service.into(),
            address: "192.168.1.50".into(),
            port: 1234,
            txt: Default::default(),
        }],
        ..Default::default()
    };

    let rt = rt();
    let mut cache = SurveyCache::default();
    cache.merge(rt.describe_scan(&index, heard("_test-finder._tcp")));
    cache.merge(rt.describe_scan(&index, heard("_test-other._tcp")));

    let row = &cache.found[0];
    assert_eq!(row.installed.as_deref(), Some("test.finder"));
    assert_eq!(row.candidates.len(), 1);
    assert_eq!(row.candidates[0].driver_id, "test.other");
}

#[test]
fn authenticated_setup_replaces_a_weak_discovery_name() {
    use driver_sdk::host::Candidate;
    use junod::discovery::survey::{Sighting, SurveyCache};

    let mut cache = SurveyCache::default();
    cache.merge(vec![Sighting {
        name: "TP-Link 41:5B:CC".into(),
        address: "192.168.1.158".into(),
        via: "udp".into(),
        service: "udp/20002".into(),
        port: 20002,
        installed: Some("tapo.dimmer".into()),
        ..Default::default()
    }]);
    assert!(cache.learn_names(&[Candidate {
        label: "Entry Lights".into(),
        driver_id: "tapo.dimmer".into(),
        properties: [("Address".into(), serde_json::json!("192.168.1.158"))]
            .into_iter()
            .collect(),
        ..Default::default()
    }]));
    assert_eq!(cache.found[0].name, "Entry Lights");
    assert!(!cache.learn_names(&[Candidate {
        label: "Wrong child".into(),
        driver_id: "some.other.driver".into(),
        properties: [("Address".into(), serde_json::json!("192.168.1.158:20002"))]
            .into_iter()
            .collect(),
        ..Default::default()
    }]));
}

/// The machine the controller runs on is not a device to add to the house.
///
/// It answers every browse — a Mac advertises AirPlay, RAOP and companion-link at itself — and
/// before this it sat at the top of the Discovery pane, above the bridge somebody came to add.
#[test]
fn the_controllers_own_host_is_not_a_sighting() {
    let rt = rt();
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog");

    let mut mine = if_addrs::get_if_addrs()
        .expect("this machine has interfaces")
        .into_iter()
        .map(|i| i.addr.ip().to_string())
        .filter(|a| a != "127.0.0.1" && !a.contains(':'))
        .collect::<Vec<_>>();
    mine.sort();
    let ours = mine
        .first()
        .expect("at least one non-loopback address")
        .clone();

    let at = |address: &str| junod::discovery::mdns::Found {
        name: format!("thing._test-finder._tcp.local."),
        service: "_test-finder._tcp".into(),
        address: address.to_string(),
        port: 1234,
        txt: Default::default(),
    };

    let seen = rt.describe_scan(
        &empty,
        junod::discovery::survey::RawScan {
            mdns: vec![at(&ours), at("127.0.0.1"), at("192.168.1.174")],
            ..Default::default()
        },
    );

    assert_eq!(
        seen.iter().map(|s| s.address.as_str()).collect::<Vec<_>>(),
        ["192.168.1.174"],
        "only the device that is actually somewhere else",
    );
}

/// A television answering two protocols keeps both drivers' claims.
///
/// A Hisense Roku TV answers `roku:ecp` over SSDP and advertises `_airplay._tcp` over mDNS.
/// Collapsing to one row is right — it is one television — but collapsing by dropping meant
/// the surviving claim was decided by which protocol name sorted first, and `mdns` beat
/// `ssdp`, so the driver that correctly claimed it lost to one that did not.
#[test]
fn one_device_claimed_over_two_protocols_keeps_both_offers() {
    let rt = rt();
    let index = Index::parse(
        r#"{"schema":1,"drivers":[
            {"id":"roku.tv","name":"Roku TV","manufacturer":"Roku","repo":"junohouse/roku",
             "discovery":{"ssdp":["roku:ecp"]},
             "versions":[{"version":"1.0.0","core":"","url":"u","sha256":"a","size":1}]},
            {"id":"apple.tv","name":"Apple TV","manufacturer":"Apple","repo":"junohouse/apple-tv",
             "discovery":{"mdns":["_airplay._tcp"]},
             "versions":[{"version":"1.0.0","core":"","url":"u","sha256":"a","size":1}]}
        ]}"#,
    )
    .expect("parses");

    let seen = rt.describe_scan(
        &index,
        junod::discovery::survey::RawScan {
            mdns: vec![junod::discovery::mdns::Found {
                name: "40in Hisense Roku TV._airplay._tcp.local.".into(),
                service: "_airplay._tcp".into(),
                address: "192.168.1.157".into(),
                port: 7000,
                txt: Default::default(),
            }],
            ssdp: vec![junod::discovery::ssdp::Found {
                address: "192.168.1.157".into(),
                target: "roku:ecp".into(),
                server: "Roku UPnP/1.0".into(),
                location: String::new(),
                usn: String::new(),
            }],
            ..Default::default()
        },
    );

    assert_eq!(seen.len(), 1, "one television, one row");
    let mut offered = seen[0]
        .candidates
        .iter()
        .map(|c| c.driver_id.as_str())
        .collect::<Vec<_>>();
    offered.sort();
    assert_eq!(
        offered,
        ["apple.tv", "roku.tv"],
        "both claims survive the collapse — whichever is right, order must not decide it",
    );
    assert_eq!(
        seen[0].name, "40in Hisense Roku TV",
        "the name its owner gave it over mDNS, not the SSDP version banner",
    );
}

/// Two drivers that ship in one package are one offer.
///
/// `roku.tv` and `roku.player` both claim anything answering `roku:ecp` and both live in
/// `roku-1.0.0.junodrv`, so a television carried two Install buttons for a single download —
/// and asked somebody to choose between them, which the driver settles for itself by reading
/// `is-tv` during setup.
#[test]
fn drivers_shipping_in_one_package_are_offered_once() {
    let rt = rt();
    let index = Index::parse(
        r#"{"schema":1,"drivers":[
            {"id":"roku.tv","name":"Roku TV","manufacturer":"Roku","repo":"junohouse/roku",
             "discovery":{"ssdp":["roku:ecp"]},
             "versions":[{"version":"1.0.0","core":"","url":"https://x/roku-1.0.0.junodrv","sha256":"a","size":1}]},
            {"id":"roku.player","name":"Roku Player","manufacturer":"Roku","repo":"junohouse/roku",
             "discovery":{"ssdp":["roku:ecp"]},
             "versions":[{"version":"1.0.0","core":"","url":"https://x/roku-1.0.0.junodrv","sha256":"a","size":1}]}
        ]}"#,
    )
    .expect("parses");

    let seen = rt.describe_scan(
        &index,
        junod::discovery::survey::RawScan {
            ssdp: vec![junod::discovery::ssdp::Found {
                address: "192.168.1.157".into(),
                target: "roku:ecp".into(),
                server: "Roku UPnP/1.0".into(),
                location: String::new(),
                usn: String::new(),
            }],
            ..Default::default()
        },
    );

    assert_eq!(seen[0].candidates.len(), 1, "one package, one Install");
    assert_eq!(
        seen[0].candidates[0].name, "Roku",
        "named for the package, not for whichever of its drivers matched first — \
         `Roku Player` on a television is worse than saying `Roku`",
    );
}

/// The package name is whole words, and never nothing.
#[test]
fn a_package_name_is_what_its_drivers_agree_on() {
    let rt = rt();
    let entry = |id: &str, name: &str| {
        format!(
            r#"{{"id":"{id}","name":"{name}","manufacturer":"m","repo":"r",
                 "discovery":{{"ssdp":["x:y"]}},
                 "versions":[{{"version":"1.0.0","core":"","url":"https://x/p.junodrv","sha256":"a","size":1}}]}}"#
        )
    };
    let claim = |a: &str, b: &str| {
        let index = Index::parse(&format!(
            r#"{{"schema":1,"drivers":[{},{}]}}"#,
            entry("one", a),
            entry("two", b)
        ))
        .expect("parses");
        let seen = rt.describe_scan(
            &index,
            junod::discovery::survey::RawScan {
                ssdp: vec![junod::discovery::ssdp::Found {
                    address: "192.168.1.9".into(),
                    target: "x:y".into(),
                    server: String::new(),
                    location: String::new(),
                    usn: String::new(),
                }],
                ..Default::default()
            },
        );
        seen[0].candidates[0].name.clone()
    };

    assert_eq!(
        claim("Philips Hue Bridge", "Philips Hue Bulb"),
        "Philips Hue"
    );
    assert_eq!(
        claim("Screen", "Screenshot"),
        "Screen",
        "whole words — a shared prefix of characters would call these both `Screen`, which \
         is only right by accident here and wrong the moment it is `Scr`",
    );
    assert_eq!(
        claim("Denon AVR", "Marantz AVR"),
        "Denon AVR",
        "nothing in common, so one of the real names rather than an empty label",
    );
}

/// Adding from Discovery must not re-run the search that found it.
///
/// The wizard opens by listening — four seconds of multicast, then a list to choose from.
/// Reaching it by pressing Add on a row means both halves already happened: the device is on
/// screen and it is the one being pointed at.
#[test]
fn a_row_seeds_the_setup_flow_it_starts() {
    use junod::discovery::survey::SurveyCache;

    let rt = rt();
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog");
    let mut cache = SurveyCache::default();
    cache.merge(rt.describe_scan(
        &empty,
        junod::discovery::survey::RawScan {
            mdns: vec![junod::discovery::mdns::Found {
                name: "Hue Bridge - 6010C6._test-finder._tcp.local.".into(),
                service: "_test-finder._tcp".into(),
                address: "192.168.1.174".into(),
                port: 443,
                txt: [("bridgeid".to_string(), "001788fffe6010c6".to_string())]
                    .into_iter()
                    .collect(),
            }],
            ..Default::default()
        },
    ));

    let seed = cache
        .seed_for("192.168.1.174")
        .expect("the row that was pressed");
    let candidate = &seed["mdns_candidates"][0];
    assert_eq!(candidate["address"], "192.168.1.174");
    assert_eq!(
        candidate["port"], 443,
        "the port the flow would have had to listen again for"
    );
    assert_eq!(
        candidate["txt"]["bridgeid"], "001788fffe6010c6",
        "and what it said about itself, which a flow uses to tell two of them apart",
    );

    assert!(
        cache.seed_for("192.168.1.99").is_none(),
        "an address nothing was found at seeds nothing, and the flow searches as before",
    );
}

/// A television answering on two services hands its driver the port of the right one.
///
/// The bug this fixes, with the shape of the real thing: a VIZIO V505-H9 publishes
/// `_viziocast._tcp` on 7345 and `_airplay._tcp` on 7000. Only one row is kept per address, so
/// which service it leads with is whichever replied in the last four-second window — and the
/// set arrived under AirPlay. Its setup flow read `mdns_candidates[0]`, dialled 7000, hung
/// until the connect timed out, and reported that the address was wrong about a television
/// answering perfectly on 7345.
#[test]
fn a_device_on_two_services_leads_with_the_one_its_driver_asked_for() {
    use junod::discovery::survey::SurveyCache;

    const CLAIMS_ONE_OF_TWO: &str = r#"
[driver]
id = "test.tv"
name = "TV (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[discovery]
mdns = ["_test-cast._tcp"]
"#;

    let mut rt = rt();
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(CLAIMS_ONE_OF_TWO).expect("parses"),
        std::sync::Arc::new(Nothing),
    )
    .expect("loads");

    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog");
    let mut cache = SurveyCache::default();
    let heard = |service: &str, port: u16, txt: &[(&str, &str)]| {
        junod::discovery::mdns::Found {
            name: format!("Living Room.{service}.local."),
            service: service.into(),
            address: "192.168.1.175".into(),
            port,
            txt: txt
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        }
    };
    // Two windows, because that is how this happens: one listen rarely hears every service a
    // device offers, and the second must not unsay the first.
    cache.merge(rt.describe_scan(
        &empty,
        junod::discovery::survey::RawScan {
            mdns: vec![heard("_test-cast._tcp", 7345, &[("hsp", "7345")])],
            ..Default::default()
        },
    ));
    cache.merge(rt.describe_scan(
        &empty,
        junod::discovery::survey::RawScan {
            mdns: vec![heard("_test-air._tcp", 7000, &[("manufacturer", "Test")])],
            ..Default::default()
        },
    ));

    // One row, because a picker showing one television twice is worse than showing it once.
    assert_eq!(cache.found.len(), 1, "still one row per device");

    let seed = cache.seed_for("192.168.1.175").expect("the row that was pressed");
    let both = seed["mdns_candidates"]
        .as_array()
        .expect("every service it answered on");
    assert_eq!(both.len(), 2, "not just the one that replied last: {both:?}");

    // Unordered, the leading service is whichever answered last — here AirPlay, which is the
    // losing coin toss.
    assert_eq!(both[0]["service"], "_test-air._tcp");

    let ordered = junod::discovery::start_seed_with(&rt, "test.tv", seed);
    let first = &ordered["mdns_candidates"][0];
    assert_eq!(
        first["service"], "_test-cast._tcp",
        "the driver's own rule decides which it reads first",
    );
    assert_eq!(first["port"], 7345, "and it carries that service's port");
    assert_eq!(
        first["txt"]["hsp"], "7345",
        "and that service's TXT, not a union of every service's",
    );
    assert_eq!(
        ordered["mdns_candidates"].as_array().map(Vec::len),
        Some(2),
        "nothing is dropped — a driver may still want to look at the rest",
    );
}

/// The prompt goes when the thing it offered is in the project.
///
/// "Found Hue Bridge - 6010C6" has done its job the moment the bridge is added, and a bell
/// still ringing for something you added ten minutes ago is a bell nobody reads.
#[test]
fn adopting_a_device_withdraws_the_prompt_that_offered_it() {
    use driver_sdk::host::Candidate;

    let mut rt = rt();
    rt.notify_about(
        "device_found",
        "192.168.1.174",
        "Found Hue Bridge - 6010C6",
        "192.168.1.174 · test.finder is installed and can drive it.",
    );
    assert_eq!(rt.notifications(false).len(), 1);

    rt.adopt_under(
        &Candidate {
            label: "Hue Bridge".into(),
            kind: "bridge".into(),
            driver_id: "test.finder".into(),
            // The port the driver stores; the survey only ever knew the host.
            properties: [(
                "Address".to_string(),
                serde_json::json!("192.168.1.174:443"),
            )]
            .into_iter()
            .collect(),
            verified: String::new(),
            room: String::new(),
            capabilities: Default::default(),
        },
        "test.finder",
        None,
        None,
        None,
    )
    .expect("adopts");

    assert!(
        rt.notifications(false).is_empty(),
        "the prompt should have been withdrawn, still had {:?}",
        rt.notifications(false),
    );
}

/// One television, three services, three different names for it.
///
/// A VIZIO is `Living Room` over AirPlay and `V505-H9-5a8aae4d0515af67d4f8a711ee2f17d6` over
/// Chromecast. Taking whichever answered first put the second one on screen.
#[test]
fn the_name_kept_is_the_one_a_person_chose() {
    let rt = rt();
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog");

    let at = |service: &str, name: &str| junod::discovery::mdns::Found {
        name: format!("{name}.{service}.local."),
        service: service.into(),
        address: "192.168.1.175".into(),
        port: 8009,
        txt: Default::default(),
    };

    // Chromecast first, so the naive "first one wins" would take it.
    let seen = rt.describe_scan(
        &empty,
        junod::discovery::survey::RawScan {
            mdns: vec![
                at(
                    "_googlecast._tcp",
                    "V505-H9-5a8aae4d0515af67d4f8a711ee2f17d6",
                ),
                at("_airplay._tcp", "Living Room"),
            ],
            ..Default::default()
        },
    );

    assert_eq!(seen.len(), 1, "one television");
    assert_eq!(seen[0].name, "Living Room");

    // A dashed UUID is not five short hex runs that each pass — it is an identifier.
    let seen = rt.describe_scan(
        &empty,
        junod::discovery::survey::RawScan {
            mdns: vec![
                at(
                    "_remotepairing._tcp",
                    "5B07FE77-DFCE-44B4-B55A-8C4A1F0D9E22",
                ),
                at("_airplay._tcp", "Kitchen Speaker"),
            ],
            ..Default::default()
        },
    );
    assert_eq!(seen[0].name, "Kitchen Speaker");
}

/// A device already in the project is not something to be told about.
///
/// The pane stopped listing them; the bell did not, so a Hue bridge added an hour ago was
/// still being offered for setup in the notification list.
#[test]
fn nothing_is_announced_about_a_device_already_in_the_project() {
    use junod::discovery::survey::{Sighting, SurveyCache};

    let bridge = Sighting {
        name: "Hue Bridge - 6010C6".into(),
        address: "192.168.1.174".into(),
        via: "mdns".into(),
        service: "_hue._tcp".into(),
        port: 443,
        installed: Some("signify.hue.bridge".into()),
        candidates: Vec::new(),
        announced: Default::default(),
        reply: Vec::new(),
        ..Default::default()
    };

    let mut cache = SurveyCache::default();
    let here: std::collections::BTreeSet<String> =
        ["192.168.1.174".to_string()].into_iter().collect();
    assert!(
        cache.newly_actionable(&[bridge.clone()], &here).is_empty(),
        "it is already added; there is nothing to offer",
    );

    // And the same sighting is worth saying when it is not in the project.
    let mut cache = SurveyCache::default();
    assert_eq!(
        cache.newly_actionable(&[bridge], &Default::default()).len(),
        1
    );
}

/// A Roku answers `roku:ecp`, not mDNS. Seeding only the mDNS list meant it got no seed at
/// all — core ran a fresh five-second search, and the driver then asked which result was meant.
#[test]
fn a_seed_lands_under_the_protocol_that_found_it() {
    use junod::discovery::survey::{Sighting, SurveyCache};

    let at = |via: &str, address: &str| Sighting {
        name: "40in Hisense Roku TV".into(),
        address: address.into(),
        via: via.into(),
        service: "roku:ecp".into(),
        port: 8060,
        installed: Some("roku.player".into()),
        candidates: Vec::new(),
        announced: Default::default(),
        reply: Vec::new(),
        ..Default::default()
    };

    let mut cache = SurveyCache::default();
    cache.merge(vec![
        at("ssdp", "192.168.1.157"),
        at("mdns", "192.168.1.174"),
    ]);

    let roku = cache
        .seed_for("192.168.1.157")
        .expect("the row that was pressed");
    assert_eq!(roku["ssdp_candidates"][0]["address"], "192.168.1.157");
    assert_eq!(roku["mdns_candidates"].as_array().map(Vec::len), Some(0));

    let hue = cache
        .seed_for("192.168.1.174")
        .expect("and the other way round");
    assert_eq!(hue["mdns_candidates"][0]["address"], "192.168.1.174");
    assert_eq!(hue["ssdp_candidates"].as_array().map(Vec::len), Some(0));
}

/// Deleting a device puts it back in front of somebody: it is on the network and nothing is
/// driving it. Without this, the prompt it was given an hour ago suppressed it for good.
#[test]
fn removing_a_device_makes_it_offerable_again() {
    use junod::discovery::survey::{Sighting, SurveyCache};

    let bridge = Sighting {
        name: "Hue Bridge - 6010C6".into(),
        address: "192.168.1.174".into(),
        via: "mdns".into(),
        service: "_hue._tcp".into(),
        port: 443,
        installed: Some("signify.hue.bridge".into()),
        candidates: Vec::new(),
        announced: Default::default(),
        reply: Vec::new(),
        ..Default::default()
    };
    let here: std::collections::BTreeSet<String> =
        ["192.168.1.174".to_string()].into_iter().collect();

    let mut cache = SurveyCache::default();
    // Announced once while it was not in the project.
    assert_eq!(
        cache
            .newly_actionable(&[bridge.clone()], &Default::default())
            .len(),
        1
    );
    // Added: nothing more to say, and the scan records that it is in the project.
    cache.forget_removed(&here);
    assert!(cache.newly_actionable(&[bridge.clone()], &here).is_empty());

    // Deleted. It should be offered again rather than remembered as already announced.
    assert_eq!(
        cache.forget_removed(&Default::default()),
        vec!["192.168.1.174".to_string()]
    );
    assert_eq!(
        cache.newly_actionable(&[bridge], &Default::default()).len(),
        1,
        "on the network, nothing driving it — that is something to discover",
    );
}

/// A laptop is not a device, and the pane should stop offering one.
///
/// The mDNS meta-query browses every service type the network advertises, which is what lets a
/// controller with no drivers find a Hue bridge at all. The cost is that a MacBook answers
/// `_raop._tcp` and an iPhone answers `_remotepairing._tcp` — services no driver has ever
/// declared, and nothing will ever drive either.
///
/// Marked rather than dropped: a television answers on two service types and only one of them
/// is declared, the other being how its setup flow learns which port to pair on, and the two
/// arrive in different listen windows. So everything heard is kept and the pane decides.
#[test]
fn a_service_nothing_browses_for_is_marked_as_unasked_for() {
    let rt = rt();
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog");

    let raw = junod::discovery::survey::RawScan {
        mdns: vec![
            // What a MacBook shouts. Nothing declares `_raop._tcp` — Denon's driver used to
            // and deliberately stopped, precisely because it claimed every Mac in the house.
            junod::discovery::mdns::Found {
                name: "Benjamin's MacBook Pro._raop._tcp.local.".into(),
                service: "_raop._tcp".into(),
                address: "192.168.1.40".into(),
                port: 7000,
                txt: Default::default(),
            },
            // And the type the installed driver actually browses for.
            junod::discovery::mdns::Found {
                name: "thing._test-finder._tcp.local.".into(),
                service: "_test-finder._tcp".into(),
                address: "192.168.1.50".into(),
                port: 1234,
                txt: Default::default(),
            },
        ],
        ..Default::default()
    };

    let seen = rt.describe_scan(&empty, raw);
    let of = |service: &str| {
        seen.iter()
            .find(|s| s.service == service)
            .unwrap_or_else(|| panic!("nothing is dropped: {service}"))
    };
    assert!(
        of("_test-finder._tcp").browsed,
        "somebody browses for this, which is why it was heard at all"
    );
    assert!(
        !of("_raop._tcp").browsed,
        "nothing browses for this, so the pane has no reason to show it"
    );
}

/// Except when nothing is declared at all, which is the case the meta-query exists for.
///
/// A fresh controller with no drivers and an unreachable catalog has no basis to say nobody
/// asked for something, and answering "nobody" would hide the network instead of tidying it.
#[test]
fn with_nothing_declared_everything_counts_as_asked_for() {
    let bare = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog");

    let raw = junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: "Hue Bridge - 6010C6._hue._tcp.local.".into(),
            service: "_hue._tcp".into(),
            address: "192.168.1.50".into(),
            port: 443,
            txt: Default::default(),
        }],
        ..Default::default()
    };

    let seen = bare.describe_scan(&empty, raw);
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0].browsed,
        "with no drivers and no catalog, everything heard is worth showing"
    );
}

/// What a Caséta bridge does, with the vendor swapped for the test one.
///
/// `_lutron._tcp` answers to `Lutron Status` in every house that has one — a service label, not
/// a name — and a row reading that says nothing about what is on the network. A name that
/// repeats the manufacturer back is the vendor talking, and the driver that claims it knows
/// what the product is called. A name somebody actually chose has to survive that.
#[test]
fn a_product_label_gives_way_to_the_claiming_drivers_name_and_a_chosen_name_does_not() {
    let rt = rt();
    let empty = Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog");
    let announcing = |instance: &str| junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: format!("{instance}._test-finder._tcp.local."),
            service: "_test-finder._tcp".into(),
            address: "192.168.1.50".into(),
            port: 1234,
            txt: Default::default(),
        }],
        ..Default::default()
    };

    let seen = rt.describe_scan(&empty, announcing("Test Status"));
    assert_eq!(
        seen[0].name, "Finder (test)",
        "a name that says the manufacturer back is the product talking, not somebody naming it",
    );

    let seen = rt.describe_scan(&empty, announcing("Living Room"));
    assert_eq!(
        seen[0].name, "Living Room",
        "the name somebody chose is the whole reason to read the instance name at all",
    );
}
