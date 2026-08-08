//! Does one panicking request kill the house permanently?

use driver_sdk::proxy::ProxyRegistry;
use parking_lot::Mutex;
use std::sync::Arc;

#[test]
fn one_panic_while_holding_the_house_does_not_end_it() {
    let rt = Arc::new(Mutex::new(
        junod::demo::house(ProxyRegistry::bundled().unwrap()).expect("a demo house"),
    ));

    // One request panics while it holds the lock. Exactly what a bug in any handler does.
    let doomed = Arc::clone(&rt);
    let _ = std::thread::spawn(move || {
        let _held = doomed.lock();
        panic!("a bug in one request");
    })
    .join();

    // Everything after it.
    let still_works = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let held = rt.lock();
        held.project.rooms.len()
    }));
    assert!(
        still_works.is_ok(),
        "one panicking request poisoned the runtime — every request after it panics too, so \
         the house is dead until somebody restarts it"
    );
}
