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

/// A request whose body is not text. The underlay is a picture, and the whole point of the route
/// is that it reads the bytes rather than believing the `Content-Type` — which is why this sends a
/// deliberately wrong one and expects it to be ignored.
fn request_raw(port: u16, method: &str, path: &str, payload: &[u8]) -> Vec<u8> {
    let mut sock = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    write!(
        sock,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: image/png\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    )
    .expect("write");
    sock.write_all(payload).expect("write body");
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).expect("read");
    raw
}

/// The JSON a raw-bodied request answered with.
fn raw_json(raw: &[u8]) -> Value {
    serde_json::from_slice(split_body(raw))
        .unwrap_or_else(|e| panic!("not JSON: {e}\n{}", String::from_utf8_lossy(raw)))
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

/// A two-room bungalow drawn against the dummy house's own room ids.
fn a_plan(living: u32, kitchen: u32) -> Value {
    json!({
        "w": 10.4, "h": 7.3, "wall": 0.2,
        "storeys": [{
            "id": "0", "name": "Ground", "level": 0,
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
        }],
        "placement": { "rooms": { living.to_string():
                           { "storey": "0", "x": 0.2, "y": 0.2, "w": 5.0, "h": 4.0 } },
                       "devices": {} }
    })
}

/// The same house as `a_plan`, in the shape it was drawn in before storeys existed: no
/// `storeys` key, the rooms and openings and stairs at the top, and an arrangement that says
/// where without saying which floor.
///
/// This is not a museum piece. It is what is sitting in every `config.db` that has ever had a
/// plan drawn on it, and what the next `PUT` from an old drawing tool still sends.
fn a_plan_as_drawn_before_storeys(living: u32, kitchen: u32) -> Value {
    let ground = a_plan(living, kitchen)["storeys"][0].clone();
    json!({
        "w": 10.4, "h": 7.3, "wall": 0.2,
        "rooms": ground["rooms"],
        "openings": ground["openings"],
        "items": ground["items"],
        "placement": { "rooms": { living.to_string(): { "x": 0.2, "y": 0.2, "w": 5.0, "h": 4.0 } },
                       "devices": {} }
    })
}

/// The rooms of the one floor a bungalow has.
fn ground_rooms(plan: &Value) -> &Vec<Value> {
    plan["storeys"][0]["rooms"]
        .as_array()
        .expect("a ground floor with rooms on it")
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
    // One floor with nothing on it, rather than a building with no floors. A drawing tool that
    // opened onto no storey at all would have no canvas to put the first wall on.
    assert_eq!(plan["storeys"].as_array().unwrap().len(), 1);
    assert_eq!(plan["storeys"][0]["level"], json!(0));
    assert_eq!(ground_rooms(&plan).len(), 0);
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

/// The one that matters, over the wire this time.
///
/// A plan drawn before storeys existed has no `storeys` key, and reading it as a building with
/// no floors would take somebody's house out of `config.db` on the next request that saved the
/// project — which is nearly all of them. Nothing journals a plan edit, so there would be no
/// copy to put back.
///
/// It does *not* come back byte-for-byte, and that is deliberate: it comes back as the same
/// house on a ground floor. Re-emitting the old shape for single-storey plans would be a second
/// serializer free to disagree with the first, silently.
#[test]
fn a_plan_drawn_before_storeys_existed_keeps_its_rooms() {
    let rt = demo_house();
    let (living, kitchen) = rooms_of(&rt);
    let port = start(rt, None);

    let legacy = a_plan_as_drawn_before_storeys(living, kitchen);
    assert_eq!(
        request(port, "PUT", "/floorplan", Some(&legacy.to_string()))["ok"],
        json!(true),
        "an old drawing tool's PUT is still a drawable plan",
    );

    let back = request(port, "GET", "/floorplan", None);
    assert_eq!(
        back,
        a_plan(living, kitchen),
        "the same house, now on a floor"
    );

    // Spelled out as well as compared whole, so a failure says which half was lost rather than
    // printing two plans side by side and leaving somebody to diff them.
    assert_eq!(back["storeys"].as_array().unwrap().len(), 1);
    assert_eq!(back["storeys"][0]["name"], json!("Ground"));
    assert_eq!(ground_rooms(&back).len(), 2, "both rooms");
    assert_eq!(back["storeys"][0]["rooms"][1]["roomId"], json!(kitchen));
    assert_eq!(back["storeys"][0]["openings"].as_array().unwrap().len(), 1);
    assert_eq!(back["storeys"][0]["items"][0]["id"], json!("i1"));
    // And the arrangement, which is the half that could not survive unaltered: it said where
    // without saying which floor, and there was only one floor for it to have meant.
    assert_eq!(
        back["placement"]["rooms"][living.to_string()]["storey"],
        json!("0")
    );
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
    assert_eq!(ground_rooms(&back).len(), 2, "both shapes kept");
    assert_eq!(back["storeys"][0]["rooms"][0]["roomId"], json!(living));
    assert!(
        back["storeys"][0]["rooms"][1].get("roomId").is_none(),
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
    assert_eq!(ground_rooms(&back).len(), 2);
    assert_eq!(back["storeys"][0]["rooms"][0]["roomId"], json!(living));
    assert!(back["storeys"][0]["rooms"][1].get("roomId").is_none());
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

/// A real one-pixel PNG, header and all.
///
/// Written out as bytes rather than decoded from base64 so the file has no test-only dependency,
/// and used whole rather than as the eight-byte signature alone because the export test compares
/// what came out of the zip against what went in — a fixture that is only a header would pass that
/// comparison while proving nothing about the bytes in between.
const A_PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x50,
    0x0f, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xa9, 0x8c, 0x21, 0x00, 0x00, 0x00, 0x00, b'I', b'E',
    b'N', b'D', 0xae, 0x42, 0x60, 0x82,
];

/// The one test the underlay's trust boundary is for, plus the backup that would otherwise lose it.
///
/// These are client-supplied bytes handed back to a browser from core's own origin — the origin
/// holding every pairing key in the house — on a service with no auth and
/// `Access-Control-Allow-Origin: *`. An SVG stored as `image/png` and served back is stored XSS
/// there, so the sniff and the `nosniff` header are both checked, and the refusal is checked to
/// have stored *nothing* rather than merely to have said no.
#[test]
fn an_underlay_is_sniffed_stored_and_travels_with_an_export() {
    let dir = std::env::temp_dir().join(format!("juno-underlay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(Mutex::new(Store::open(&dir).expect("a store")));

    let rt = demo_house();
    let (living, kitchen) = rooms_of(&rt);
    let port = start(rt, Some(Arc::clone(&store)));

    // Nothing yet, and saying so rather than answering with an empty picture.
    assert!(request(port, "GET", "/floorplan/underlay", None)["error"].is_string());

    // An SVG in a request that claims `image/png`. This is the attack, and it has to be refused
    // before anything is written — a controller that stores it and refuses to serve it is one
    // `Content-Type` fix away from serving it.
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    let refused = raw_json(&request_raw(port, "POST", "/floorplan/underlay", svg));
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("not a PNG or a JPEG"),
        "{refused}"
    );
    assert!(
        request(port, "GET", "/floorplan/underlay", None)["error"].is_string(),
        "the refused SVG was stored anyway",
    );

    // The same attack wearing the signature. A prefix is not a format: this got through a bare
    // `starts_with` and was stored and served back as `image/png`, with `nosniff` the only thing
    // left between it and a script running on the origin that holds every pairing key.
    let mut dressed = b"\x89PNG\r\n\x1a\n".to_vec();
    dressed.extend_from_slice(br#"<svg onload="alert(1)"></svg>"#);
    let refused = raw_json(&request_raw(port, "POST", "/floorplan/underlay", &dressed));
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("not a PNG or a JPEG"),
        "{refused}"
    );
    assert!(
        request(port, "GET", "/floorplan/underlay", None)["error"].is_string(),
        "an SVG wearing the PNG signature was stored anyway",
    );
    // And a JPEG's SOI followed by a stuffed byte, which is never a marker.
    let refused = raw_json(&request_raw(
        port,
        "POST",
        "/floorplan/underlay",
        b"\xFF\xD8\xFF\x00junk",
    ));
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("not a PNG or a JPEG"),
        "{refused}"
    );

    // Nine megabytes. `MAX_BODY` is 128 MB and global, so the cap is the route's own.
    let huge = {
        let mut v = A_PNG.to_vec();
        v.resize(9 * 1024 * 1024, 0);
        v
    };
    let big = raw_json(&request_raw(port, "POST", "/floorplan/underlay", &huge));
    assert!(big["error"].as_str().unwrap().contains("8 MB"), "{big}");
    assert!(request(port, "GET", "/floorplan/underlay", None)["error"].is_string());

    let kept = raw_json(&request_raw(port, "POST", "/floorplan/underlay", A_PNG));
    assert_eq!(kept["ok"], json!(true), "{kept}");
    assert_eq!(kept["mime"], json!("image/png"));
    assert_eq!(kept["bytes"], json!(A_PNG.len()));

    let back = request_bytes(port, "GET", "/floorplan/underlay", None);
    let head = String::from_utf8_lossy(&back).to_ascii_lowercase();
    assert!(head.contains("x-content-type-options: nosniff"), "{head}");
    assert!(head.contains("content-type: image/png"), "{head}");
    assert_eq!(split_body(&back), A_PNG, "the bytes came back changed");

    // The picture is not in the plan document, which is the reason it is in a table of its own:
    // the project is re-serialized to `config.db` after every request that changes anything.
    let mut drawn = a_plan(living, kitchen);
    drawn["underlay"] = json!({ "x": 0.2, "y": 0.2, "w": 9.0, "h": 6.0, "fade": 0.35 });
    assert_eq!(
        request(port, "PUT", "/floorplan", Some(&drawn.to_string()))["ok"],
        json!(true),
    );
    assert_eq!(
        request(port, "GET", "/floorplan", None),
        drawn,
        "where it sits round-trips"
    );

    // And the backup carries it. A plan pointing at a calibrated rectangle of nothing is a restore
    // that silently lost half of what somebody was in the middle of doing.
    let raw = request_bytes(port, "GET", "/export", None);
    let archive = split_body(&raw).to_vec();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive.clone())).expect("an archive");
    let mut carried = Vec::new();
    let mut project = Vec::new();
    {
        use std::io::Read;
        zip.by_name("underlay.png")
            .expect("the archive carries the scan")
            .read_to_end(&mut carried)
            .expect("readable");
        zip.by_name("project.json")
            .expect("and the project")
            .read_to_end(&mut project)
            .unwrap();
    }
    assert_eq!(carried, A_PNG);

    assert_eq!(
        raw_json(&request_raw(port, "DELETE", "/floorplan/underlay", b""))["ok"],
        json!(true)
    );
    assert!(request(port, "GET", "/floorplan/underlay", None)["error"].is_string());

    // And back in. Carrying the picture out is only half a backup: a plan pointing at a calibrated
    // rectangle of nothing is a restore that lost what somebody was in the middle of doing.
    assert_eq!(
        raw_json(&request_raw(port, "POST", "/import", &archive))["ok"],
        json!(true)
    );
    assert_eq!(
        split_body(&request_bytes(port, "GET", "/floorplan/underlay", None)),
        A_PNG
    );

    // A bare `project.json` — every export before archives existed was one — cannot carry a
    // picture, so restoring one leaves this controller showing a different house. Keeping the last
    // one's scan would put a drafting aid for a building nobody is looking at under the new walls.
    assert_eq!(
        raw_json(&request_raw(port, "POST", "/import", &project))["ok"],
        json!(true)
    );
    assert!(
        request(port, "GET", "/floorplan/underlay", None)["error"].is_string(),
        "importing a house with no scan left the last one's behind",
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Three bytes that sniff as a JPEG. Only the magic matters — nothing in core looks inside the
/// picture — and it being visibly *not* the PNG above is the whole point of it here.
const A_JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];

/// A `.junoproj` built by hand, so a test can post one that is wrong in exactly one way.
fn archive_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

/// An import refused whole must not have already thrown the scan away on the way to refusing it.
///
/// The picture is not in the project document — that is the point of the table it lives in — so it
/// is not covered by "an import is a restore, all or nothing" unless the order says so. Written
/// after a review found the opposite: a `.junoproj` whose `project.json` would not parse left the
/// house exactly as it was and the drawing board pointing at bytes that no longer existed, with no
/// Undo anywhere on the page to put them back.
///
/// The last case is the other door into the same table. A zip entry is bounded by what it unpacks
/// to, not by what it weighs, and deflate turns a run of zeros into about a thousandth of itself —
/// so the eight-megabyte cap the POST route enforces has to be enforced here or it is not a cap.
#[test]
fn a_refused_import_leaves_the_scan_where_it_was() {
    let dir = std::env::temp_dir().join(format!("juno-refused-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(Mutex::new(Store::open(&dir).expect("a store")));
    let port = start(demo_house(), Some(Arc::clone(&store)));

    assert_eq!(
        raw_json(&request_raw(port, "POST", "/floorplan/underlay", A_PNG))["ok"],
        json!(true)
    );
    let project = {
        let raw = request_bytes(port, "GET", "/export", None);
        let mut zip =
            zip::ZipArchive::new(std::io::Cursor::new(split_body(&raw).to_vec())).expect("archive");
        let mut json = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_name("project.json").unwrap(), &mut json).unwrap();
        json
    };

    // A bare document that is not a document. Nothing is imported, so nothing is thrown away.
    let broken = raw_json(&request_raw(port, "POST", "/import", b"{ not json at all"));
    assert!(
        broken["error"]
            .as_str()
            .unwrap()
            .contains("not a Juno project file"),
        "{broken}"
    );
    assert_eq!(
        split_body(&request_bytes(port, "GET", "/floorplan/underlay", None)),
        A_PNG,
        "a refused document deleted the scan",
    );

    // An archive carrying a picture and no project. The picture must not land: the import it came
    // with did not.
    let orphan = archive_of(&[("underlay.png", A_JPEG)]);
    let no_project = raw_json(&request_raw(port, "POST", "/import", &orphan));
    assert!(
        no_project["error"]
            .as_str()
            .unwrap()
            .contains("no project.json"),
        "{no_project}"
    );
    assert_eq!(
        split_body(&request_bytes(port, "GET", "/floorplan/underlay", None)),
        A_PNG,
        "a refused archive replaced the scan anyway",
    );

    // Nine megabytes of zeros behind a PNG header, which is about nine kilobytes of zip. The import
    // itself is fine; the picture in it is not one this will serve back, and the archive is answered
    // the way an archive with no picture in it is.
    let bomb = {
        let mut v = A_PNG.to_vec();
        v.resize(9 * 1024 * 1024, 0);
        v
    };
    let packed = archive_of(&[("project.json", &project), ("underlay.png", &bomb)]);
    assert!(
        packed.len() < 64 * 1024,
        "the fixture is meant to be tiny: {}",
        packed.len()
    );
    assert_eq!(
        raw_json(&request_raw(port, "POST", "/import", &packed))["ok"],
        json!(true)
    );
    assert!(
        request(port, "GET", "/floorplan/underlay", None)["error"].is_string(),
        "nine megabytes went into config.db through the archive door",
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// The other half of the same promise, over the wire: a house nobody is tracing anything over
/// serializes exactly as it did before this existed. Every byte-equality assertion in this file
/// depends on it, and a `"underlay": null` would fail all of them at once.
#[test]
fn a_plan_with_nothing_to_trace_grows_no_underlay_key() {
    let rt = demo_house();
    let (living, kitchen) = rooms_of(&rt);
    let port = start(rt, None);
    request(
        port,
        "PUT",
        "/floorplan",
        Some(&a_plan(living, kitchen).to_string()),
    );
    let back = request(port, "GET", "/floorplan", None);
    assert!(back.get("underlay").is_none(), "{back}");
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
