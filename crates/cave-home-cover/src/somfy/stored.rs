// SPDX-License-Identifier: Apache-2.0
//! What is remembered of the box in the data folder: its certificate, and which
//! device has which name of the settings.

use cave_home_freeathome::Fingerprint;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::path::Path;

/// The file in the data folder that says which box is the one of this home.
/// Without it, the next one that takes the token is.
pub const FILE_NAME: &str = "somfy.json";

#[derive(Serialize, Deserialize)]
struct Content {
    certificate: String,
    /// The names in the settings, by the addresses of the devices.
    #[serde(default)]
    names: BTreeMap<String, String>,
}

/// What is remembered of the box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub certificate: Fingerprint,
    /// The name in the settings that a device had last, by its address.
    pub names: BTreeMap<String, String>,
}

/// What was remembered in `folder`, `None` if nothing was.
pub fn load(folder: &Path) -> io::Result<Option<Stored>> {
    let text = match fs::read(folder.join(FILE_NAME)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        text => text?,
    };
    let Content { certificate, names } = serde_json::from_slice(&text)?;
    let certificate = certificate.parse().map_err(io::Error::other)?;
    Ok(Some(Stored { certificate, names }))
}

/// Remember `stored` in `folder`. The file has its name only when all of it is
/// written.
pub fn save(folder: &Path, stored: Stored) -> io::Result<()> {
    let mut content = serde_json::to_vec_pretty(&Content {
        certificate: stored.certificate.to_string(),
        names: stored.names,
    })?;
    content.push(b'\n');
    let unfinished = folder.join(format!(".{FILE_NAME}.unfinished"));
    // What an interrupted start has left there.
    match fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let written = cave_home_files::create(&unfinished).and_then(|mut file| {
        file.write_all(&content)?;
        file.sync_all()?;
        fs::rename(&unfinished, folder.join(FILE_NAME))
    });
    if let Err(error) = written {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    // The new name is on the disk as well.
    File::open(folder)?.sync_all()
}
