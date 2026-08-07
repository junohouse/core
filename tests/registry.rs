//! The driver catalog: version resolution, discovery matching, and the certified/sideloaded
//! distinction that must survive installation.

use junod::driver::catalog::{Discovered, Index, Installed, InstalledSet, Origin};
use semver::Version;

const INDEX: &str = r#"{
  "schema": 1,
  "generated": "2026-07-28T00:00:00Z",
  "drivers": [
    {
      "id": "sony.bravia.ip",
      "name": "Sony Bravia (IP)",
      "manufacturer": "Sony",
      "repo": "Juno-Certified-Drivers/sony-bravia-ip",
      "proxies": ["tv", "media_player"],
      "runtime": "wasm",
      "discovery": { "mdns": ["_bravia._tcp"], "mac_oui": ["FC:F1:52"] },
      "versions": [
        { "version": "1.0.0", "core": ">=0.1", "url": "u/1.0.0", "sha256": "a", "size": 100 },
        { "version": "1.2.0", "core": ">=0.4", "url": "u/1.2.0", "sha256": "b", "size": 120 },
        { "version": "2.0.0", "core": ">=0.9", "url": "u/2.0.0", "sha256": "c", "size": 200 }
      ]
    },
    {
      "id": "acme.relay8",
      "name": "Acme 8-Relay Board",
      "repo": "Juno-Certified-Drivers/acme-relay8",
      "proxies": ["relay"],
      "runtime": "declarative",
      "discovery": { "mdns": ["_acme._tcp"] },
      "versions": [
        { "version": "3.1.0", "core": ">=0.2", "url": "u/3.1.0", "sha256": "d", "size": 90 }
      ]
    }
  ]
}"#;

fn index() -> Index {
    let i = Index::parse(INDEX).expect("parses");
    i.check_schema().expect("schema is supported");
    i
}

#[test]
fn core_picks_the_newest_release_it_can_actually_run() {
    let idx = index();
    let bravia = idx.get("sony.bravia.ip").unwrap();

    // An older controller is offered the newest build that still supports it, not the newest
    // build that exists — stranding old installations is the failure mode here.
    assert_eq!(
        bravia.best_for(&Version::new(0, 4, 0)).unwrap().version,
        "1.2.0"
    );
    assert_eq!(
        bravia.best_for(&Version::new(0, 2, 0)).unwrap().version,
        "1.0.0"
    );
    assert_eq!(
        bravia.best_for(&Version::new(1, 0, 0)).unwrap().version,
        "2.0.0"
    );
    assert!(bravia.best_for(&Version::new(0, 0, 1)).is_none());

    // And it can say why the newest is not on offer.
    let blocked = bravia.blocked_for(&Version::new(0, 4, 0));
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].version, "2.0.0");
    assert_eq!(blocked[0].core_req, ">=0.9");
}

#[test]
fn an_unparseable_core_requirement_blocks_rather_than_guesses() {
    let idx = Index::parse(
        r#"{"schema":1,"drivers":[{"id":"x","name":"X","versions":[
             {"version":"1.0.0","core":"whenever","url":"u"}]}]}"#,
    )
    .unwrap();
    assert!(
        idx.get("x")
            .unwrap()
            .best_for(&Version::new(9, 9, 9))
            .is_none()
    );
}

#[test]
fn a_newer_index_schema_is_refused_not_partially_read() {
    let idx = Index::parse(r#"{"schema":99,"drivers":[]}"#).unwrap();
    assert!(idx.check_schema().is_err());
}

#[test]
fn discovery_matches_drivers_that_are_not_installed_yet() {
    let idx = index();

    let found = Discovered {
        mdns: vec!["_bravia._tcp".into()],
        ..Default::default()
    };
    let hits = idx.match_discovery(&found);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "sony.bravia.ip");

    // Nothing on the network we recognise -> no suggestions, not a wrong one.
    let stranger = Discovered {
        mdns: vec!["_printer._tcp".into()],
        ..Default::default()
    };
    assert!(idx.match_discovery(&stranger).is_empty());
}

#[test]
fn mac_ouis_match_regardless_of_separator_style() {
    let idx = index();
    for mac in ["FC:F1:52:AB:CD:EF", "fc-f1-52-ab-cd-ef", "FCF152ABCDEF"] {
        let found = Discovered {
            mac: Some(mac.into()),
            ..Default::default()
        };
        assert_eq!(
            idx.match_discovery(&found).len(),
            1,
            "`{mac}` should match the Sony OUI"
        );
    }

    let other = Discovered {
        mac: Some("00:11:22:33:44:55".into()),
        ..Default::default()
    };
    assert!(idx.match_discovery(&other).is_empty());
}

#[test]
fn the_catalog_answers_what_can_i_use_for_this() {
    let idx = index();
    assert_eq!(idx.providing("relay").len(), 1);
    assert_eq!(idx.providing("tv").len(), 1);
    assert!(idx.providing("thermostat").is_empty());
}

#[test]
fn sideloaded_drivers_stay_labelled_and_are_never_auto_updated() {
    let idx = index();
    let mut installed = InstalledSet::default();

    installed.insert(Installed {
        driver_id: "sony.bravia.ip".into(),
        version: "1.0.0".into(),
        origin: Origin::Certified {
            repo: "Juno-Certified-Drivers/sony-bravia-ip".into(),
            version: "1.0.0".into(),
        },
    });
    installed.insert(Installed {
        driver_id: "acme.relay8".into(),
        version: "1.0.0".into(),
        origin: Origin::Sideloaded {
            filename: "acme-relay8-custom.junodrv".into(),
            installed_at: "2026-07-28T10:00:00Z".into(),
        },
    });

    let updates = installed.updates(&idx, &Version::new(0, 4, 0));

    // The certified one is offered 1.2.0. The sideloaded one is left alone even though the
    // registry has a newer build under the same id — we did not build what is installed, so
    // replacing it would be overwriting the integrator's work.
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].0.driver_id, "sony.bravia.ip");
    assert_eq!(updates[0].1.version, "1.2.0");

    assert_eq!(installed.sideloaded().count(), 1);
    assert_eq!(
        installed.drivers["acme.relay8"].origin.badge(),
        "Third-party"
    );
    assert_eq!(
        installed.drivers["sony.bravia.ip"].origin.badge(),
        "Certified"
    );
}

#[test]
fn origin_survives_a_round_trip_through_the_project_file() {
    let origin = Origin::Sideloaded {
        filename: "custom.junodrv".into(),
        installed_at: "2026-07-28T10:00:00Z".into(),
    };
    let json = serde_json::to_string(&origin).unwrap();
    assert!(json.contains("sideloaded"), "{json}");
    let back: Origin = serde_json::from_str(&json).unwrap();
    assert_eq!(back, origin);
    assert!(!back.auto_updates());
}
