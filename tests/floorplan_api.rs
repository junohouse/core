//! The floorplan over a real socket, and across a restart.
//!
//! The model is unit-tested next to itself. What is tested here is the part that made moving
//! plans into core worth doing: that a plan drawn on one machine is on the controller, comes
//! back byte-for-byte on another, survives the process dying, and cannot be replaced by
//! something undrawable. A `localStorage` floorplan had none of those properties, and the
//! last one is the one an API has to earn — the drawing tool is no longer the only writer.

use driver_sdk::proxy::ProxyRegistry;
use junod::floorplan::Floorplan;
use junod::house::store::Store;
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

fn start(rt: Runtime, store: Option<Arc<Mutex<Store>>>) -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("a free port")
        .local_addr()
        .unwrap()
        .port();
    let rt = Arc::new(Mutex::new(rt));
    std::thread::spawn(move || {
        let _ = junod::api::serve_with(rt, &format!("127.0.0.1:{port}"), store);
    });
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return port;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never came up on {port}");
}

fn request(port: u16, method: &str, path: &str, body: Option<&str>) -> Value {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let payload = body.unwrap_or("");
    write!(
        sock,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )
    .expect("write");
    let mut raw = String::new();
    sock.read_to_string(&mut raw).expect("read");
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    serde_json::from_str(body)
        .unwrap_or_else(|e| panic!("{method} {path} sent non-JSON: {e}\n{raw}"))
}

/// As `request`, without assuming the answer is text. `/export` is a zip.
fn request_bytes(port: u16, method: &str, path: &str, payload: Option<&str>) -> Vec<u8> {
    use std::io::Read;
    let payload = payload.unwrap_or("");
    let mut sock = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    write!(
        sock,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )
    .expect("write");
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).expect("read");
    raw
}

/// Everything after the blank line that ends the headers.
fn split_body(raw: &[u8]) -> &[u8] {
    raw.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| &raw[at + 4..])
        .unwrap_or(raw)
}

fn demo_house() -> Runtime {
    junod::demo::house(ProxyRegistry::bundled().expect("bundled proxies load"))
        .expect("the dummy house builds")
}

/// A two-room plan drawn against the dummy house's own room ids.
fn a_plan(living: u32, kitchen: u32) -> Value {
    json!({
        "w": 10.4, "h": 7.3, "wall": 0.2,
        "rooms": [
            { "id": "r1", "name": "Living Room", "shape": "rect", "x": 0.2, "y": 0.2,
              "w": 5.0, "h": 4.0, "cut": { "w": 0.4, "h": 0.4 }, "turn": 0, "roomId": living },
            { "id": "r2", "name": "Kitchen", "shape": "l", "x": 5.4, "y": 0.2,
              "w": 4.0, "h": 3.5, "cut": { "w": 0.4, "h": 0.4 }, "turn": 1, "roomId": kitchen },
        ],
        "openings": [
            { "id": "o1", "kind": "door", "x": 5.3, "y": 2.0, "width": 0.9, "along": "v" },
        ],
        "items": [
            { "id": "i1", "kind": "stairs", "x": 6.0, "y": 4.5, "w": 1.0, "h": 3.0,
              "turn": 0, "steps": 13, "going": "up" },
        ],
        "placement": { "rooms": { living.to_string(): { "x": 0.2, "y": 0.2, "w": 5.0, "h": 4.0 } },
                       "devices": {} }
    })
}

fn rooms_of(rt: &Runtime) -> (u32, u32) {
    let id = |key: &str| rt.project.room_by_key(key).expect("the demo room").id;
    (id("living_room"), id("kitchen"))
}

#[test]
fn a_fresh_house_has_a_blank_canvas_rather_than_nothing() {
    let port = start(demo_house(), None);
    let plan = request(port, "GET", "/floorplan", None);
    // Not `null`, and not an error. A drawing tool opening a house that has never been drawn
    // should get a canvas to draw on, with the defaults already in it.
    assert_eq!(plan["w"], json!(10.4));
    assert_eq!(plan["wall"], json!(0.2));
    assert_eq!(plan["rooms"].as_array().unwrap().len(), 0);
}

#[test]
fn a_plan_comes_back_exactly_as_it_was_drawn() {
    let rt = demo_house();
    let (living, kitchen) = rooms_of(&rt);
    let port = start(rt, None);

    let drawn = a_plan(living, kitchen);
    assert_eq!(
        request(port, "PUT", "/floorplan", Some(&drawn.to_string()))["ok"],
        json!(true)
    );

    // Byte-for-byte, not merely equivalent: the drawing tool derives outlines, walls and
    // dimension chains from these numbers, and a value that came back as 4 instead of 4.0 or
    // lost its `roomId` would move a wall.
    assert_eq!(request(port, "GET", "/floorplan", None), drawn);
}

#[test]
fn an_undrawable_plan_is_refused_whole() {
    let port = start(demo_house(), None);
    let good = json!({ "w": 8.0, "h": 6.0, "wall": 0.2, "rooms": [], "openings": [],
                       "items": [], "placement": { "rooms": {}, "devices": {} } });
    request(port, "PUT", "/floorplan", Some(&good.to_string()));

    let bad = json!({
        "w": 0.0, "h": 7.3, "wall": 9.0,
        "rooms": [{ "id": "r1", "name": "X", "shape": "rect", "x": 0.0, "y": 0.0,
                    "w": 0.1, "h": 3.0, "cut": { "w": 0.4, "h": 0.4 }, "turn": 9 }],
    });
    let reply = request(port, "PUT", "/floorplan", Some(&bad.to_string()));
    assert!(reply["error"].is_string());
    // Every problem, not the first: a plan arrives whole and is corrected whole.
    assert_eq!(reply["problems"].as_array().unwrap().len(), 4);

    // And the house still has the plan it had. Storing the drawable half would leave it with
    // a drawing nobody drew.
    assert_eq!(request(port, "GET", "/floorplan", None)["w"], json!(8.0));
}

#[test]
fn a_shape_claiming_a_room_that_does_not_exist_is_unlinked_not_refused() {
    let rt = demo_house();
    let (living, _) = rooms_of(&rt);
    let port = start(rt, None);

    // 9999 is nobody. This is what an export drawn on another house looks like when it lands
    // here — the walls are still worth keeping, the link is not.
    let plan = a_plan(living, 9999);
    let reply = request(port, "PUT", "/floorplan", Some(&plan.to_string()));
    assert_eq!(reply["ok"], json!(true));
    assert_eq!(reply["unlinked"], json!([9999]));

    let back = request(port, "GET", "/floorplan", None);
    assert_eq!(
        back["rooms"].as_array().unwrap().len(),
        2,
        "both shapes kept"
    );
    assert_eq!(back["rooms"][0]["roomId"], json!(living));
    assert!(
        back["rooms"][1].get("roomId").is_none(),
        "the orphan link is gone"
    );
}

#[test]
fn a_plan_survives_the_controller_being_restarted() {
    let dir = std::env::temp_dir().join(format!("juno-plan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let (living, kitchen, drawn) = {
        let rt = demo_house();
        let (living, kitchen) = rooms_of(&rt);
        let store = Arc::new(Mutex::new(Store::open(&dir).expect("a store")));
        let port = start(rt, Some(Arc::clone(&store)));

        let drawn = a_plan(living, kitchen);
        request(port, "PUT", "/floorplan", Some(&drawn.to_string()));
        (living, kitchen, drawn)
    };

    // A different controller reading the same three files — which is what a restart is.
    let store = Store::open(&dir).expect("reopening");
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    junod::demo::load(&mut rt).expect("the virtual drivers load");
    rt.restore(&store).expect("restoring");

    assert_eq!(serde_json::to_value(&rt.project.floorplan).unwrap(), drawn);
    // And the rooms it was drawn against came back under the same ids, or the links in it
    // would be pointing at nothing.
    assert_eq!(rooms_of(&rt), (living, kitchen));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deleting_a_room_unlinks_its_shape_and_leaves_the_walls() {
    let rt = demo_house();
    let (living, kitchen) = rooms_of(&rt);
    let port = start(rt, None);
    request(
        port,
        "PUT",
        "/floorplan",
        Some(&a_plan(living, kitchen).to_string()),
    );

    request(
        port,
        "POST",
        "/room/remove",
        Some(&json!({ "room": kitchen }).to_string()),
    );

    let back = request(port, "GET", "/floorplan", None);
    assert_eq!(back["rooms"].as_array().unwrap().len(), 2);
    assert_eq!(back["rooms"][0]["roomId"], json!(living));
    assert!(back["rooms"][1].get("roomId").is_none());
}

#[test]
fn the_plan_travels_with_an_export() {
    let rt = demo_house();
    let (living, kitchen) = rooms_of(&rt);
    let port = start(rt, None);
    let drawn = a_plan(living, kitchen);
    request(port, "PUT", "/floorplan", Some(&drawn.to_string()));

    // The export is the backup artifact and the thing you carry to a new controller. A plan
    // that did not travel in it would be lost by exactly the operation meant to preserve
    // everything.
    //
    // Read as bytes, not as text: `/export` is a `.junoproj` archive — the project's JSON plus
    // the driver packages it needs — so a plan is inside `project.json` within a zip rather than
    // at the top of a JSON response. The archive is what the backup actually is, so the test
    // opens it the way a restore would.
    let raw = request_bytes(port, "GET", "/export", None);
    let body = split_body(&raw);
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(body)).expect("an archive");
    let mut json = String::new();
    {
        use std::io::Read;
        zip.by_name("project.json")
            .expect("the archive carries the project")
            .read_to_string(&mut json)
            .expect("readable");
    }
    let bundle: Value = serde_json::from_str(&json).expect("valid JSON");
    assert_eq!(bundle["project"]["floorplan"], drawn);
}

#[test]
fn a_project_saved_before_floorplans_existed_still_opens() {
    // The old document shape, verbatim: no `floorplan` key at all.
    let old = json!({ "devices": [], "bindings": [], "rooms": [
        { "id": 1, "key": "kitchen", "title": "Kitchen", "bindings": [],
          "video_sink": null, "audio_sink": null } ] });
    let project: junod::house::project::Project =
        serde_json::from_value(old).expect("the old shape still loads");
    assert!(project.floorplan.is_empty());
    assert_eq!(project.floorplan, Floorplan::default());
}
