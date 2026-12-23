// SPDX-License-Identifier: Apache-2.0
//! A picture of the moment from a camera.

use super::hands::Hands;
use super::protect::ProtectWire;
use crate::error::UnifiError;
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

/// A camera at the console.
pub struct Lens(String);

impl Lens {
    pub fn new(id: &str) -> Self {
        Self(id.to_owned())
    }
}

/// Pictures of the moment, for whoever shows the cameras of the home. A clone
/// is the same.
#[derive(Clone)]
pub struct Pictures {
    wire: Option<Arc<ProtectWire>>,
    hands: Hands,
    /// By entity id.
    lenses: Arc<Mutex<HashMap<String, Lens>>>,
}

impl Pictures {
    pub(super) fn new(wire: Option<Arc<ProtectWire>>, hands: Hands) -> Self {
        Self {
            wire,
            hands,
            lenses: Arc::default(),
        }
    }

    pub(super) fn has(&self, entity_id: String, lens: Lens) {
        self.lenses.lock().insert(entity_id, lens);
    }

    /// What the camera with this entity id, `camera.front_door` say, sees now.
    ///
    /// # Errors
    /// The home has no such camera, or there is no picture of it now.
    pub async fn take(&self, entity_id: &str) -> Result<Picture, PictureError> {
        let camera = self.lenses.lock().get(entity_id).map(|lens| lens.0.clone());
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
