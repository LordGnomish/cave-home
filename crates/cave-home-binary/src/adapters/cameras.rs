// SPDX-License-Identifier: Apache-2.0
//! The cameras of the home, for the adapters that show what they see.

use cave_home_unifi::home::Pictures;
use std::sync::{Arc, PoisonError, RwLock};

/// Takes pictures with the cameras of whichever adapter has them. A clone is the
/// same.
#[derive(Clone, Default)]
pub struct Cameras(Arc<RwLock<Option<Pictures>>>);

impl Cameras {
    /// From now on these are the cameras.
    pub fn are(&self, pictures: Pictures) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(pictures);
    }

    fn now(&self) -> Option<Pictures> {
        let cameras = self.0.read();
        cameras.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// What the camera with this entity id sees now, as the file of a picture.
    ///
    /// # Errors
    /// Why there is none, as the rest of a sentence.
    pub async fn picture(&self, camera: String) -> Result<Vec<u8>, String> {
        let pictures = self.now();
        let pictures = pictures.ok_or("no camera of your home gives pictures")?;
        let taken = pictures.take(&camera).await;
        taken
            .map(|picture| picture.jpeg)
            .map_err(|error| error.to_string())
    }
}
