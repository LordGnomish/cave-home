// SPDX-License-Identifier: Apache-2.0
//! `update.install` with a `version`, and a `backup` that is `true` or `false`
//! (`components/update/services.py`).
//!
//! Home Assistant also remembers a version that somebody does not want (`skip`,
//! `clear_skipped`), which asks nothing of the device. This home does not.

use super::{Kind, Service};
use crate::command::Install;
use crate::feature::update::{BACKUP, INSTALL, SPECIFIC_VERSION};
use crate::service::{Entity, Field};
use crate::{Command, ControlError};
use serde_json::Value;

pub const UPDATE: Kind = Kind {
    domain: "update",
    features: |_| 0,
    services: &[Service {
        name: "install",
        takes: &[&["version", "backup"]],
        needs: &[INSTALL],
        read: |fields| {
            let version = fields.get("version").map(Field::text).transpose()?;
            let backup = fields.get("backup").map(Field::yes_or_no).transpose()?;
            let wanted = Install {
                version,
                backup: backup.unwrap_or(false),
            };
            Ok(Box::new(move |device| {
                possible(device, &wanted)?;
                Ok(Command::Install(wanted.clone()))
            }))
        },
    }],
};

/// `_async_install`: an error unless `device` can do what is `wanted` now.
fn possible(device: &Entity, wanted: &Install) -> Result<(), ControlError> {
    let said = |name| {
        let said = device.state.attributes.get(name);
        said.filter(|said| !said.is_null())
    };
    let latest = said("latest_version");
    let why = if wanted.version.is_some() && !device.can(SPECIFIC_VERSION) {
        "the device only takes the latest version"
    } else if wanted.version.is_none() && (latest.is_none() || latest == said("installed_version"))
    {
        "there is no new version for the device"
    } else if wanted.backup && !device.can(BACKUP) {
        "the device cannot save what is on it first"
    } else if said("in_progress").is_some_and(|busy| *busy != Value::Bool(false)) {
        "the device is installing a version already"
    } else {
        return Ok(());
    };
    Err(ControlError::Unsuitable(why.to_owned()))
}
