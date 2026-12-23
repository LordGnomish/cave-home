// SPDX-License-Identifier: Apache-2.0
//! A picture of the moment from a camera.

use super::hands::Hands;
use super::protect::ProtectWire;
use crate::error::UnifiError;
use cave_home_hub::OwnEntity;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;

/// How a JPEG begins.
const JPEG: [u8; 3] = [0xff, 0xd8, 0xff];

/// A picture as the camera has made it.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// The bytes of a JPEG file.
    pub jpeg: Vec<u8>,
}

/// Without the picture.
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("bytes", &self.jpeg.len())
            .finish()
    }
}

/// Why there is no picture.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PictureError {
    #[error("`{0}` is no camera of your UniFi console")]
    NoCamera(String),
    #[error("the camera gives no picture at the moment")]
    NoPicture,
    #[error("your UniFi console does not answer")]
    NoAnswer,
}

/// Pictures of the moment, for whoever shows the cameras of the home. A clone
/// is the same.
#[derive(Clone)]
pub struct Pictures {
    wire: Option<Arc<ProtectWire>>,
    hands: Hands,
    /// What each camera of the console is in the home, by its id there.
    cameras: Arc<Mutex<HashMap<String, OwnEntity>>>,
}

impl Pictures {
    pub(super) fn new(wire: Option<Arc<ProtectWire>>, hands: Hands) -> Self {
        Self {
            wire,
            hands,
            cameras: Arc::default(),
        }
    }

    /// The home has the camera `id` of the console.
    pub(super) fn has(&self, id: &str, own: OwnEntity) {
        self.cameras.lock().insert(id.to_owned(), own);
    }

    /// The id at the console of the camera that has this entity id now.
    fn camera(&self, entity_id: &str) -> Option<String> {
        let has_it = |own: &OwnEntity| own.id().as_deref() == Some(entity_id);
        let cameras = self.cameras.lock();
        let found = cameras.iter().find(|(_, own)| has_it(own));
        let id = found.map(|(id, _)| id.clone());
        drop(cameras);
        id
    }

    /// What the camera with this entity id, `camera.front_door` say, sees now.
    ///
    /// # Errors
    /// The home has no such camera, or there is no picture of it now.
    pub async fn take(&self, entity_id: &str) -> Result<Picture, PictureError> {
        let camera = self.camera(entity_id);
        let (Some(camera), Some(wire)) = (camera, self.wire.clone()) else {
            return Err(PictureError::NoCamera(entity_id.to_owned()));
        };
        let answer = self
            .hands
            .work(async move { wire.picture(&camera).await })
            .await;
        match answer {
            Ok(answer) if answer.body.starts_with(&JPEG) => Ok(Picture { jpeg: answer.body }),
            Ok(_) | Err(UnifiError::Http { .. } | UnifiError::Decode(_)) => {
                Err(PictureError::NoPicture)
            }
            Err(_) => Err(PictureError::NoAnswer),
        }
    }
}
