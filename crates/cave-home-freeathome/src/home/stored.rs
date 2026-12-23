// SPDX-License-Identifier: Apache-2.0
//! The certificate of the access point, remembered in the data folder.

use crate::tls::Fingerprint;
use serde::{Deserialize, Serialize};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;

/// The file in the data folder that says which access point is the one of this
/// home. Without it the next one that answers is.
pub const FILE_NAME: &str = "free-at-home.json";

#[derive(Serialize, Deserialize)]
struct Stored {
    certificate: String,
}

/// The certificate that was remembered in `folder`, `None` if there is none.
pub fn load(folder: &Path) -> io::Result<Option<Fingerprint>> {
    let text = match fs::read(folder.join(FILE_NAME)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        text => text?,
    };
    let stored: Stored = serde_json::from_slice(&text)?;
    let certificate = stored.certificate.parse();
    certificate.map(Some).map_err(io::Error::other)
}

/// Remember `certificate` in `folder`. The file has its name only when all of
/// it is written.
pub fn save(folder: &Path, certificate: Fingerprint) -> io::Result<()> {
    let stored = Stored {
        certificate: certificate.to_string(),
    };
    let mut content = serde_json::to_vec_pretty(&stored)?;
    content.push(b'\n');
    let mut folders = DirBuilder::new();
    folders.recursive(true).mode(0o700).create(folder)?;
    let unfinished = folder.join(format!(".{FILE_NAME}.unfinished"));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600);
    let written = options.open(&unfinished).and_then(|mut file| {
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
