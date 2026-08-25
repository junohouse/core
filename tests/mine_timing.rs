//! How long the miner holds the house.
//!
//! Not a benchmark — a bound. `Housekeeping` runs this hourly holding the runtime lock, so
//! whatever it costs is a hiccup every room feels at once. Measured rather than assumed: at
//! demo-house scale it is tens of milliseconds, which is imperceptible, and the reason the
//! lock is still held there rather than worked around.
//!
//! What this guards is that it stays that way. It cannot see the axis that actually worries
//! me — co-occurrence pairs bindings, so an estate with two hundred of them may behave quite
//! differently from a house with fourteen — but it will catch mining getting slower per row,
//! which is the regression a person is most likely to introduce.

use junod::house::store::Store;
use junod::runtime::{Cause, Journalled};
use serde_json::json;
use std::time::Instant;

const MONDAY: i64 = 1_735_689_600;

fn device(binding: u32, key: &str, value: serde_json::Value) -> Journalled {
    Journalled::State {
        binding,
        key: key.into(),
        value,
        cause: Cause::Device,
        by: Default::default(),
    }
}

fn person(binding: u32, key: &str, value: serde_json::Value) -> Journalled {
    Journalled::State {
        binding,
        key: key.into(),
        value,
        cause: Cause::PERSON,
        by: Default::default(),
    }
}

#[test]
fn mining_a_month_is_measured_not_assumed() {
    // The demo house: thirteen devices across five rooms, which is a small estate rather than
    // a corridor. Co-occurrence pairs bindings, so binding count matters as much as row count.
    let rt = junod::demo::house(driver_sdk::proxy::ProxyRegistry::bundled().unwrap())
        .expect("a demo house");
    let bindings: Vec<u32> = rt.project.bindings.iter().map(|b| b.id).collect();
    let dir = std::env::temp_dir().join(format!("juno-mine-timing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(&dir).expect("a store");

    // A month of a household actually living somewhere: several rooms reporting through the
    // day, not one tidy evening pattern.
    let mut rows = 0usize;
    for day in 0..30 {
        for hour in 6..23 {
            let at = MONDAY + day * 86_400 + hour * 3600;
            for (n, binding) in bindings.iter().enumerate() {
                let on = (day + hour + n as i64) % 3 != 0;
                store
                    .record_at(at + n as i64, &[device(*binding, "on", json!(on))])
                    .unwrap();
                store
                    .record_at(at + 600 + n as i64, &[person(*binding, "on", json!(!on))])
                    .unwrap();
                rows += 2;
            }
        }
    }

    let now = MONDAY + 30 * 86_400;
    let started = Instant::now();
    let mined = junod::house::insight::mine_and_save(&rt, &store, now);
    let took = started.elapsed();
    let _ = std::fs::remove_dir_all(&dir);

    println!(
        "mined {rows} rows over {} bindings in {took:?} -> {:?}",
        bindings.len(),
        mined.map(|s| s.len())
    );
    assert!(
        took < std::time::Duration::from_millis(250),
        "mining held the house for {took:?} over {rows} rows. Measured at roughly 30 ms when \
         this bound was set, so something has changed by an order of magnitude — and every \
         room feels it at once, once an hour"
    );
}
