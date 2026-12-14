//! A camera's picture, fetched by the controller for whoever asked.
//!
//! The `camera` contract reports *where* a picture is and never carries one; this is the only
//! place those addresses are dereferenced. Two readers: a screen drawing a binding's picture
//! (`GET /camera/snapshot?binding=`), and a notification that wants the picture from the moment
//! it was raised (`GET /notifications/image?id=`).
//!
//! The login is the device's `Username` and `Password` properties — inherited, so the eight
//! channels of one recorder read the recorder's — and it is added here, as a header, at the last
//! moment, rather than anywhere it could be read back. State is seen by every screen and by the
//! assistant; a password in it would be seen by all of them.

use crate::house::project::BindingId;
use crate::runtime::Runtime;
use parking_lot::Mutex;
use std::collections::VecDeque;

/// Where to fetch a camera's still picture, and the login to fetch it with.
///
/// Deliberately not `Debug`: it holds a password, and a stray `{:?}` in a log line is exactly how
/// one would end up somewhere it should not be.
pub struct Source {
    url: String,
    authorization: Option<String>,
}

/// This binding's still picture, if it is a camera that has said where one is.
///
/// Only `http://`, for the reason `/artwork` gives: a device reports its own pictures on the LAN,
/// and nothing here should be reaching anywhere else on a driver's say-so.
///
/// Basic, not Digest. Every recorder in this house offers Basic on its picture path; a camera
/// that refuses it answers 401 here, and that is the day Digest is worth writing.
pub fn snapshot(rt: &Runtime, binding: BindingId) -> Option<Source> {
    use base64::Engine as _;
    let b = rt
        .project
        .binding(binding)
        .filter(|b| b.proxy_type == "camera")?;
    let url = rt.state_of(binding)?.get("snapshot")?.as_str()?.trim();
    url.strip_prefix("http://")
        .filter(|rest| !rest.is_empty())?;
    let properties = rt.project.resolved_properties(b.device);
    let property = |name: &str| {
        properties
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let (user, password) = (property("Username"), property("Password"));
    Some(Source {
        url: url.to_string(),
        authorization: (!user.is_empty()).then(|| {
            let login =
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
            format!("Basic {login}")
        }),
    })
}

/// Fetch one picture. The error never carries the request — it goes to a screen and to the log.
pub fn fetch(source: &Source) -> Result<(String, Vec<u8>), String> {
    match crate::transport::Http::fetch_binary_as(&source.url, source.authorization.as_deref()) {
        Ok((200, mime, bytes)) => Ok((mime, bytes)),
        Ok((status, _, _)) => Err(format!("the camera answered {status}")),
        Err(_) => Err("the camera did not answer".into()),
    }
}

/// Pictures taken when a notification was raised, by notification id.
///
/// In memory, like `/artwork`'s cache: what it has to outlive is somebody reaching for their
/// phone, not a restart. Bounded by count — a recorder's JPEG is a few hundred kilobytes, and
/// this is the newest few dozen of them.
static KEPT: Mutex<VecDeque<(u64, String, Vec<u8>)>> = Mutex::new(VecDeque::new());
const KEEP: usize = 32;

pub fn keep(id: u64, mime: String, bytes: Vec<u8>) {
    let mut kept = KEPT.lock();
    if kept.len() >= KEEP {
        kept.pop_front();
    }
    kept.push_back((id, mime, bytes));
}

pub fn kept(id: u64) -> Option<(String, Vec<u8>)> {
    KEPT.lock()
        .iter()
        .find(|(kept, _, _)| *kept == id)
        .map(|(_, mime, bytes)| (mime.clone(), bytes.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_picture_goes_first() {
        for id in 0..(KEEP as u64 + 1) {
            keep(10_000 + id, "image/jpeg".into(), vec![id as u8]);
        }
        assert!(kept(10_000).is_none());
        assert_eq!(kept(10_000 + KEEP as u64).unwrap().1, vec![KEEP as u8]);
    }
}
