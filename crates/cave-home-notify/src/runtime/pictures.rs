// SPDX-License-Identifier: Apache-2.0
//! The pictures of the cameras that go with messages.
//!
//! They are in the memory of the hub and never on its disk. Whoever has the
//! message has the address, which nobody can guess and which ends after a while,
//! as that of a file at ntfy does (<https://docs.ntfy.sh/config/#attachments>).

use super::limits::Limits;
use super::message::Attachment;
use super::{now, secrets};
use cave_home_hub::BoxFuture;
use hyper::body::Bytes;
use parking_lot::{Mutex, RwLock};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::timeout;

/// The page with the pictures, a name of ntfy.
pub const PATH: &str = "file";

/// Takes a picture with the camera that has this entity id.
///
/// It is one of the moment, as a file: JPEG, PNG, GIF or WebP. An error is the rest of a sentence for
/// the log, such as `the camera gives no picture at the moment`.
pub type TakePicture =
    Box<dyn Fn(String) -> BoxFuture<'static, Result<Vec<u8>, String>> + Send + Sync>;

/// One picture may take this part of the room for all of them.
const PART: usize = 4;

/// A picture somebody can fetch.
#[derive(Clone)]
pub struct Picture {
    pub kind: &'static str,
    pub bytes: Bytes,
}

struct Kept {
    name: String,
    picture: Picture,
    until: Instant,
}

pub struct Pictures {
    /// Where the phones find the hub.
    pub address: String,
    patience: Duration,
    keep_for: Duration,
    room: usize,
    take: RwLock<Option<Arc<TakePicture>>>,
    /// The oldest first.
    kept: Mutex<VecDeque<Kept>>,
}

impl Pictures {
    pub fn new(address: String, limits: &Limits) -> Self {
        Self {
            address,
            patience: limits.picture_patience,
            keep_for: limits.picture_kept,
            room: limits.picture_bytes,
            take: RwLock::default(),
            kept: Mutex::default(),
        }
    }

    pub fn take_with(&self, take: TakePicture) {
        *self.take.write() = Some(Arc::new(take));
    }

    /// Take a picture with `camera`, and keep it for a while. Returns what a message
    /// says about it.
    ///
    /// # Errors
    /// Why there is none, as the rest of a sentence.
    pub async fn take(&self, camera: &str) -> Result<Attachment, String> {
        let take = self.take.read().clone();
        let take = take.ok_or("no camera of your home gives pictures")?;
        let taken = timeout(self.patience, take(camera.to_owned())).await;
        let bytes = taken.map_err(|_| "the picture of the camera takes too long")??;
        let (kind, ending) = kind(&bytes).ok_or("what the camera gives is no picture")?;
        if bytes.len() > self.room / PART {
            return Err("the picture of the camera is too large".to_owned());
        }
        let secret = secrets::answer().map_err(|error| error.to_string())?;
        let name = format!("{secret}.{ending}");
        let camera = camera.split_once('.').map_or(camera, |(_, name)| name);
        let attachment = Attachment {
            name: format!("{camera}.{ending}"),
            url: format!("{}/{PATH}/{name}", self.address),
            kind: Some(kind.to_owned()),
            size: Some(bytes.len() as u64),
            expires: Some(now() + self.keep_for.as_secs()),
        };
        let bytes = Bytes::from(bytes);
        self.keep(name, Picture { kind, bytes });
        Ok(attachment)
    }

    fn keep(&self, name: String, picture: Picture) {
        let mut kept = self.kept.lock();
        let until = Instant::now() + self.keep_for;
        kept.push_back(Kept {
            name,
            picture,
            until,
        });
        let mut size: usize = kept.iter().map(|one| one.picture.bytes.len()).sum();
        while size > self.room {
            size -= kept.pop_front().map_or(size, |one| one.picture.bytes.len());
        }
        drop(kept);
    }

    /// The picture with this name, while it has not ended.
    pub fn get(&self, name: &str) -> Option<Picture> {
        self.forget_old();
        let kept = self.kept.lock();
        let found = kept.iter().find(|one| one.name == name);
        let picture = found.map(|one| one.picture.clone());
        drop(kept);
        picture
    }

    /// Forget those that have ended.
    pub fn forget_old(&self) {
        let now = Instant::now();
        self.kept.lock().retain(|one| one.until > now);
    }
}

/// What kind of picture begins like this, and how the name of its file ends.
const fn kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    match bytes {
        [0xff, 0xd8, 0xff, ..] => Some(("image/jpeg", "jpg")),
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some(("image/png", "png")),
        [b'G', b'I', b'F', b'8', ..] => Some(("image/gif", "gif")),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some(("image/webp", "webp")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_known_by_how_it_begins() {
        let ending = |bytes: &[u8]| kind(bytes).map(|(_, ending)| ending);
        assert_eq!(ending(b"\xff\xd8\xff\xe0"), Some("jpg"));
        assert_eq!(ending(b"\x89PNG\r\n\x1a\n"), Some("png"));
        assert_eq!(ending(b"GIF89a"), Some("gif"));
        assert_eq!(ending(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(ending(b"RIFF\0\0\0\0WAVE"), None);
        assert_eq!(ending(b"<svg>"), None);
        assert_eq!(ending(b""), None);
    }
}
