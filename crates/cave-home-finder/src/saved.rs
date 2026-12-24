// SPDX-License-Identifier: Apache-2.0
//! The list of the finder for a program or a part beside it, by the files in the
//! data folder: a command, or a page of the home.
//!
//! The finder writes what it finds within seconds, and looks every few seconds
//! whether somebody has changed what is ignored. It works without a finder that
//! runs as well.

use crate::Standing;
use crate::found::Found;
use crate::store::{KeptDevice, KeptIgnored, Read, Store};
use crate::words::FinderError;
use std::path::{Path, PathBuf};

/// What was there when the finder in the home with its data in `folder` has
/// written its list last. `None` if it never has.
///
/// # Errors
/// A file is there and cannot be read or understood.
pub fn list(folder: &Path) -> Result<Option<Vec<Found>>, FinderError> {
    let store = Store::new(folder.to_owned());
    let Some(devices) = devices(&store)? else {
        return Ok(None);
    };
    let ignored = ignored(&store)?;
    let found = devices.into_iter().map(|kept| {
        let is_ignored = ignored.iter().any(|one| !one.ids.is_disjoint(&kept.ids));
        let standing = match kept.standing {
            Standing::AtHome => Standing::AtHome,
            _ if is_ignored => Standing::Ignored,
            _ => Standing::New,
        };
        Found {
            id: kept.id,
            kind: kept.kind,
            name: kept.name,
            model: kept.model,
            unique_id: kept.unique_id,
            place: kept.place,
            details: kept.details,
            also: kept.also,
            standing,
            is_here: true,
        }
    });
    Ok(Some(found.collect()))
}

/// The device with this id is of no interest, now and after every restart.
///
/// # Errors
/// There is no such device, or it cannot be saved.
pub fn ignore(folder: &Path, id: &str) -> Result<(), FinderError> {
    let store = Store::new(folder.to_owned());
    let devices = devices(&store)?.unwrap_or_default();
    let device = devices.into_iter().find(|one| one.id == id);
    let device = device.ok_or(FinderError::NotThere)?;
    let mut ignored = ignored(&store)?;
    ignored.retain(|one| one.id != id);
    ignored.push(KeptIgnored {
        id: device.id,
        kind: device.kind,
        name: device.name,
        ids: device.ids,
    });
    save(&store, ignored)
}

/// Take back what [`ignore`] has done, also for a device that is not there.
///
/// # Errors
/// Such a device was not ignored, or it cannot be saved.
pub fn notice_again(folder: &Path, id: &str) -> Result<(), FinderError> {
    let store = Store::new(folder.to_owned());
    let devices = devices(&store)?.unwrap_or_default();
    let device = devices.into_iter().find(|one| one.id == id);
    let ids = device.map(|one| one.ids).unwrap_or_default();
    let mut ignored = ignored(&store)?;
    let before = ignored.len();
    ignored.retain(|one| one.id != id && one.ids.is_disjoint(&ids));
    if ignored.len() == before {
        return Err(FinderError::NotThere);
    }
    save(&store, ignored)
}

fn devices(store: &Store) -> Result<Option<Vec<KeptDevice>>, FinderError> {
    match store.found() {
        Ok(Read::Content((devices, _))) => Ok(Some(devices)),
        Ok(Read::None) => Ok(None),
        Ok(Read::Damaged) => Err(damaged(store.path())),
        Err(reason) => Err(unreadable(store.path(), reason)),
    }
}

fn ignored(store: &Store) -> Result<Vec<KeptIgnored>, FinderError> {
    match store.ignored() {
        Ok(Read::Content(ignored)) => Ok(ignored),
        Ok(Read::None) => Ok(Vec::new()),
        Ok(Read::Damaged) => Err(damaged(store.ignored_path())),
        Err(reason) => Err(unreadable(store.ignored_path(), reason)),
    }
}

const fn unreadable(path: PathBuf, reason: std::io::Error) -> FinderError {
    FinderError::Unreadable { path, reason }
}

const fn damaged(path: PathBuf) -> FinderError {
    FinderError::Damaged { path }
}

fn save(store: &Store, ignored: Vec<KeptIgnored>) -> Result<(), FinderError> {
    store
        .write_ignored(ignored)
        .map_err(|reason| FinderError::NotSaved {
            path: store.ignored_path(),
            reason: reason.to_string(),
        })
}
