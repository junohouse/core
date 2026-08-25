//! Serves the configurator, and forwards everything else to a controller.
//!
//! One page: the built React app in `ui/`, which is the installer's tool — rooms, devices,
//! drivers, the floorplan. It lives in this repo because it is versioned with the API it
//! draws; it is served by *this* binary rather than by `junod` because a page server has no
//! business in the process holding the pairing keys. Same repo, different process.
//!
//! The resident-facing screen is not here and never will be; that is **webui**, which ships
//! on its own.
//!
//! # Why the forwarding half exists
//!
//! The configurator asks for `/project`, `/snapshot`, `/drivers` and the rest as **relative**
//! paths, so it works unchanged whether the Vite dev server or this is in front of it.
//! Forwarding rather than pointing it at the controller's own port is what keeps it that way:
//! no build flag for an API base, no CORS, and no second address to get wrong. It is the same
//! job the dev server does in development, which is the point — one shape, both environments.
//!
//! # Why it is not the controller
//!
//! The controller holds the pairing keys and is the thing that must be up. Shipping a CSS
//! change should not restart it, and a static file server has no business in that address
//! space. So: separate process, and nothing here can touch the house except by asking the
//! controller over HTTP like any other client.
//!
//! # Nothing here is hand-written any more, and that is the point
//!
//! This was a static file server and a reverse proxy written by hand: a mime table, a
//! single-page fallback, a path-traversal guard, and a loop copying bytes between two sockets.
//! Every one of those is a solved problem with a corner in it, and the copying loop had one —
//! it wrote without flushing, so a held stream delivered nothing at all while looking correct
//! from the outside.
//!
//! `ServeDir` does the files, including the traversal guard, the mime table, conditional
//! requests and ranges. `hyper` does the forwarding, and because it streams bodies natively
//! there is no copying loop left to get wrong: an event stream is simply a body that has not
//! finished.
//!
//! ```text
//!   JUNO_LISTEN   where to listen             (default 127.0.0.1:7421)
//!   JUNO_CORE     the controller              (default http://127.0.0.1:7420)
//!   JUNO_UI       the configurator build dir  (default ui/dist, like junod's own defaults)
//!   JUNO_OSD      the on-screen display build   (default build/osd/dist, which `fetch-osd.sh`
//!                 clones and builds; the image builds its own — see core/Dockerfile)
//!   JUNO_CONTROL  where `/` and the app's "Control →" link go — point it at webui
//!                 (default /ui/, which is not a dead end but is not the resident screen)
//! ```
//!
//! ponytail: no TLS, no auth, no caching headers on the app itself. A LAN service in front of
//! a LAN service. Put a real reverse proxy in front of it the day this faces the internet.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Redirect, Response};
use std::path::PathBuf;

/// Talks HTTP/1.1 to the controller and streams bodies through untouched — which is what makes
/// `/events` work without this file knowing what an event stream is.
type Client =
    hyper_util::client::legacy::Client<hyper_util::client::legacy::connect::HttpConnector, Body>;

#[derive(Clone)]
struct Host {
    core: String,
    client: Client,
}

fn env_or(key: &str, fallback: impl Into<String>) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| fallback.into())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    junod::log::init();
    let listen = env_or("JUNO_LISTEN", "127.0.0.1:7421");
    let core = env_or("JUNO_CORE", "http://127.0.0.1:7420")
        .trim_end_matches('/')
        .to_string();
    let configurator = PathBuf::from(env_or("JUNO_UI", "ui/dist"));
    // The configurator's "Control →" link is a built-in `href="/"`, from when the resident
    // screen was served here. It is `webui` now, and where that lives is a deployment's
    // business — so `/` is a redirect, and this is what it points at. Unset, it goes back to
    // the configurator, which is at least not a dead end.
    let control = env_or("JUNO_CONTROL", "/ui/");
    // The 10ft screen, served here so the configurator can show the real one rather than a
    // drawing of it — see the `/osd` route below.
    let osd = PathBuf::from(env_or("JUNO_OSD", "build/osd/dist"));

    tracing::info!("configurator on http://{listen}/ui  —  forwarding to {core}");
    tracing::info!("\"Control →\" and / go to {control}");
    if !configurator.is_dir() {
        tracing::warn!(
            "no build at {} — run `npm run build` in ui/",
            configurator.display()
        );
    } else if let Some(age) = stale_by(&configurator) {
        // A built bundle, silently older than the source it was built from, is the most
        // expensive kind of wrong here: every fix looks like it did not work, and nothing on
        // screen says which build is on screen. This is a whole evening's debugging avoided by
        // one line at startup.
        tracing::warn!(
            "this build is {age} older than ui/src — run `npm run build` in ui/ \
             or you are looking at an old configurator"
        );
    }

    // Outlive nothing. `junod` starts this and kills it on the way out, but a controller that
    // is killed rather than asked to stop never gets to — and an orphaned configurator goes on
    // holding port 7421 and forwarding to a controller that is gone. The next one to start
    // binds the wildcard, both listeners coexist, and a browser asking for `localhost` gets
    // whichever is more specific: the dead one. That is a 502 nobody can explain from the
    // outside, and it cost an evening once.
    if std::env::var("JUNO_PARENT").is_ok() {
        tokio::spawn(async {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                // Reparented to init: whoever started us is gone.
                if unsafe { libc::getppid() } == 1 {
                    std::process::exit(0);
                }
            }
        });
    }

    if !osd.is_dir() {
        // Not a warning: an installation that ships no on-screen display is an ordinary one,
        // and the configurator hides the pane rather than drawing a broken frame.
        tracing::info!("no on-screen display build at {}", osd.display());
    }

    let listener = tokio::net::TcpListener::bind(&listen).await?;
    axum::serve(listener, router(&configurator, &osd, core, control)).await?;
    Ok(())
}

/// How far behind the sources the built bundle is, if it is behind at all.
///
/// Compared against the newest file under `src`, which is what was built from. Returns `None`
/// when the bundle is current, when there is nothing to compare against, or when either side
/// cannot be read — an unreadable tree is not evidence of anything.
fn stale_by(configurator: &std::path::Path) -> Option<String> {
    let built = std::fs::metadata(configurator.join("index.html"))
        .and_then(|m| m.modified())
        .ok()?;
    let sources = configurator.parent()?.join("src");
    let newest = newest_under(&sources)?;
    let behind = newest.duration_since(built).ok()?;
    // Under a minute is a build that finished while something was being saved, not a stale one.
    (behind.as_secs() > 60).then(|| match behind.as_secs() {
        s if s < 3600 => plural(s / 60, "minute"),
        s if s < 86400 => plural(s / 3600, "hour"),
        s => plural(s / 86400, "day"),
    })
}

fn plural(n: u64, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn newest_under(dir: &std::path::Path) -> Option<std::time::SystemTime> {
    let mut newest = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(at).ok()?.filter_map(Result::ok) {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_) => {
                    if let Ok(when) = entry.metadata().and_then(|m| m.modified())
                        && newest.is_none_or(|had| when > had)
                    {
                        newest = Some(when);
                    }
                }
                Err(_) => {}
            }
        }
    }
    newest
}

/// Everything this serves, in one place so it can be exercised without a socket.
fn router(
    configurator: &std::path::Path,
    osd: &std::path::Path,
    core: String,
    control: String,
) -> axum::Router {
    // Anything under `/ui` that is not a file is the app itself: its router owns those paths,
    // not the disk. `ServeDir` refuses to serve outside the root whatever the URL says, so the
    // traversal guard is its rather than ours.
    let index = configurator.join("index.html");
    let app_files = tower_http::services::ServeDir::new(configurator)
        .fallback(tower_http::services::ServeFile::new(index));

    let host = Host {
        core,
        client: hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
            .build_http(),
    };

    // The on-screen display, as itself.
    //
    // The configurator needs a way to arrange a room's tiles that looks like the screen they
    // will appear on, and the only thing that looks like that screen is that screen: a second
    // drawing of it in the configurator would be a second implementation of every tile, and the
    // two would disagree the first time either changed. So it is served here and shown in a
    // frame — same origin, so its own relative `/snapshot` reaches the controller through the
    // forwarder below exactly as the configurator's does.
    //
    // A separate build from a separate repo, because it also ships separately: onto a Pi, in a
    // card image, from `pi-osd-os`. Nothing here reaches outside this repo to find it — the
    // container builds its own into the image, and `fetch-osd.sh` clones one into `build/` for
    // a checkout. A deployment with neither is an ordinary installation rather than an error,
    // and the Navigator tab simply does not appear.
    let osd_index = osd.join("index.html");
    let osd_files = tower_http::services::ServeDir::new(osd)
        .fallback(tower_http::services::ServeFile::new(osd_index));

    axum::Router::new()
        .route(
            "/",
            axum::routing::get(|| async move { Redirect::temporary(&control) }),
        )
        .nest_service("/ui", app_files)
        .nest_service("/osd", osd_files)
        // Everything else belongs to the controller.
        .fallback(forward)
        .with_state(host)
}

/// Pass a request through to the controller and stream the answer back.
///
/// The body goes both ways untouched, which is the whole reason this is four lines of plumbing
/// rather than a copying loop: `/artwork` is a JPEG that must not be decoded, and `/events` is
/// a body that never ends. Neither needs special-casing when nothing is buffering.
async fn forward(State(host): State<Host>, mut request: Request) -> Response {
    let path = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/");
    let Ok(uri) = format!("{}{path}", host.core).parse() else {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            format!("`{path}` is not a usable path"),
        )
            .into_response();
    };
    *request.uri_mut() = uri;

    // An upgrade is not a request/response, so it cannot be handled by returning the answer:
    // once both ends have agreed, the bytes belong to whatever protocol they agreed on and
    // nothing here understands it. The two upgraded halves are joined instead.
    //
    // Without this the configurator's terminal fails at the handshake, and the symptom is a
    // websocket that closes immediately — which reads as the far end refusing rather than as a
    // proxy that never offered.
    let upgrading = request
        .headers()
        .get(axum::http::header::UPGRADE)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    if upgrading {
        return upgrade(host, request).await;
    }

    // The controller is on another connection, so this one's `Host` is not its business.
    request.headers_mut().remove(axum::http::header::HOST);

    match host.client.request(request).await {
        Ok(answer) => answer.into_response(),
        // The controller being down is the common case — it restarts, this does not — so say
        // which address failed rather than just "error".
        Err(e) => (
            axum::http::StatusCode::BAD_GATEWAY,
            format!("cannot reach the controller at {}: {e}", host.core),
        )
            .into_response(),
    }
}

/// Join the two halves of an upgraded connection.
///
/// The handshake is forwarded like any other request — the controller answers `101` with its own
/// `Sec-WebSocket-Accept`, computed from the key the *browser* sent, which is why the key is
/// passed through untouched rather than regenerated. Afterwards both sides are hijacked and
/// copied into each other, and neither this function nor anything else here has an opinion about
/// what is in them.
async fn upgrade(host: Host, mut request: Request) -> Response {
    // Kept before the request is consumed, so this end can be hijacked once the far end agrees.
    let ours = hyper::upgrade::on(&mut request);
    request.headers_mut().remove(axum::http::header::HOST);

    let answer = match host.client.request(request).await {
        Ok(answer) => answer,
        Err(e) => {
            return (
                axum::http::StatusCode::BAD_GATEWAY,
                format!("cannot reach the controller at {}: {e}", host.core),
            )
                .into_response();
        }
    };
    // Anything but `101` is the controller declining, and it has said why in the body — a
    // missing agent, a bad target. Passed straight back rather than replaced with a proxy error.
    if answer.status() != axum::http::StatusCode::SWITCHING_PROTOCOLS {
        return answer.into_response();
    }

    let (parts, body) = answer.into_parts();
    let theirs = hyper::upgrade::on(hyper::Response::from_parts(parts.clone(), body));

    tokio::spawn(async move {
        let (Ok(ours), Ok(theirs)) = (ours.await, theirs.await) else {
            return;
        };
        let mut ours = hyper_util::rt::TokioIo::new(ours);
        let mut theirs = hyper_util::rt::TokioIo::new(theirs);
        // Bidirectional and byte-for-byte. A websocket is framed, but the frames are the far
        // end's business: anything that parsed them here would be a second implementation to
        // get wrong, and masking alone is a reason not to.
        let _ = tokio::io::copy_bidirectional(&mut ours, &mut theirs).await;
    });

    // The `101` itself, with the controller's headers, so the browser completes its handshake
    // against the accept key it is expecting.
    Response::from_parts(parts, Body::empty())
}

#[cfg(test)]
mod staleness_tests {
    use super::stale_by;

    /// The trap this exists for: a bundle served from disk, older than the source it was built
    /// from, with nothing anywhere saying so. Every fix then looks like it did not land.
    #[test]
    fn an_old_bundle_is_called_out() {
        let root = std::env::temp_dir().join(format!("juno-stale-{}", std::process::id()));
        let (dist, src) = (root.join("dist"), root.join("src"));
        std::fs::create_dir_all(&dist).expect("dist");
        std::fs::create_dir_all(src.join("pages")).expect("src");

        std::fs::write(dist.join("index.html"), "<html>").expect("bundle");
        // Written after the bundle, which is what editing a file after building looks like.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(src.join("pages").join("Thing.tsx"), "// edited").expect("source");

        // Under a minute is a save racing a build, not a stale bundle.
        assert_eq!(stale_by(&dist), None);

        // Age the bundle by an hour and it is unmistakably behind.
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3700);
        set_mtime(&dist.join("index.html"), hour_ago);
        assert_eq!(stale_by(&dist).as_deref(), Some("1 hour"));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Nothing to compare against is not evidence of a stale build.
    #[test]
    fn a_tree_it_cannot_read_says_nothing() {
        assert_eq!(stale_by(std::path::Path::new("/nowhere/at/all")), None);
    }

    /// No `filetime` dependency for one test: set it through the platform call the crate wraps.
    fn set_mtime(path: &std::path::Path, when: std::time::SystemTime) {
        let secs = when
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_secs() as i64;
        let times = [libc::timeval {
            tv_sec: secs,
            tv_usec: 0,
        }; 2];
        let c = std::ffi::CString::new(path.to_string_lossy().as_bytes()).expect("path");
        assert_eq!(unsafe { libc::utimes(c.as_ptr(), times.as_ptr()) }, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    /// These do not test `ServeDir` — that is somebody else's crate, and testing it here would
    /// be the same mistake as testing solar arithmetic in `house::sun`. What they test is that
    /// it is *wired up to mean what this service promises*: that `/ui` is a single-page app,
    /// that a URL cannot reach the disk outside the build, and that `/` goes where a
    /// deployment said. Those are ours however little code they take.
    fn build() -> (axum::Router, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("juno-ui-router-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("index.html"), "<!doctype html>app").unwrap();
        std::fs::write(root.join("assets/app.js"), "console.log(1)").unwrap();
        // Something real outside the build, which a traversal would be trying to reach.
        std::fs::write(root.parent().unwrap().join("juno-ui-secret"), "sk-1").unwrap();
        // The on-screen display's own build, which a deployment may not have. Pointed at a
        // directory that is not there on purpose: a missing one must not be an error.
        let osd = root.join("no-osd-here");
        (
            router(&root, &osd, "http://127.0.0.1:1".into(), "/ui/".into()),
            root,
        )
    }

    async fn get(router: &axum::Router, path: &str) -> (axum::http::StatusCode, String) {
        let request = Request::builder().uri(path).body(Body::empty()).unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn the_app_is_served_and_a_url_cannot_climb_out_of_it() {
        let (router, _root) = build();

        let (status, body) = get(&router, "/ui/assets/app.js").await;
        assert_eq!(status, 200);
        assert_eq!(body, "console.log(1)");

        // A route the app owns rather than a file: the single-page fallback.
        let (status, body) = get(&router, "/ui/rooms/kitchen").await;
        assert_eq!(status, 200);
        assert_eq!(body, "<!doctype html>app");

        // ...and that fallback must not become a way out of the directory.
        let (_, body) = get(&router, "/ui/../juno-ui-secret").await;
        assert!(
            !body.contains("sk-1"),
            "a URL reached a file outside the build: {body}"
        );
    }

    #[tokio::test]
    async fn the_bare_address_goes_where_the_deployment_said() {
        let (router, _root) = build();
        let response = router
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert!(
            response.status().is_redirection(),
            "{:?}",
            response.status()
        );
        assert_eq!(
            response.headers()[axum::http::header::LOCATION],
            "/ui/",
            "the Control link has to land where JUNO_CONTROL points"
        );
    }

    /// The controller being unreachable is the common case — it restarts, this does not — and
    /// it must read as a gateway problem naming the address, not as a crash.
    #[tokio::test]
    async fn a_controller_that_is_down_says_so() {
        let (router, _root) = build();
        let (status, body) = get(&router, "/project").await;
        assert_eq!(status, axum::http::StatusCode::BAD_GATEWAY);
        assert!(body.contains("127.0.0.1:1"), "{body}");
    }
}
