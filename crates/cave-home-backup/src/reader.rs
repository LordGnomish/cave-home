// SPDX-License-Identifier: Apache-2.0
//! A copy has what the home itself can read.
//!
//! The home runs as a user of its own, and a person makes a copy with `sudo`.
//! What only root can read is of no use in that copy: the home could not read
//! it either. So the thread that reads does it as the user whom the data folder
//! belongs to, with the group of that folder and no other.

use rustix::process::{Gid, Uid, geteuid};
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt;

/// Whether the files of `folder` have to be read as somebody else.
pub fn is_for_somebody_else(folder: &Metadata) -> bool {
    cfg!(target_os = "linux") && geteuid().is_root() && !Uid::from_raw(folder.uid()).is_root()
}

/// Do `what` as the user whom `folder` belongs to, if this is root.
///
/// It is about this thread only, as credentials are on Linux
/// (credentials(7)); the C library is not asked, which would change all of
/// them.
///
/// # Errors
/// The kernel does not let this thread be somebody else, or not be root again.
pub fn as_owner_of<T>(folder: &Metadata, what: impl FnOnce() -> T) -> io::Result<T> {
    if !is_for_somebody_else(folder) {
        return Ok(what());
    }
    let (user, group) = (Uid::from_raw(folder.uid()), Gid::from_raw(folder.gid()));
    let back = Back::remember()?;
    change(&[group], group, user)?;
    let done = what();
    back.go()?;
    Ok(done)
}

/// Who this thread was.
struct Back {
    groups: Vec<Gid>,
    group: Gid,
    user: Uid,
    is_done: bool,
}

impl Back {
    fn remember() -> io::Result<Self> {
        Ok(Self {
            groups: rustix::process::getgroups()?,
            group: rustix::process::getegid(),
            user: geteuid(),
            is_done: false,
        })
    }

    fn again(&self) -> io::Result<()> {
        // The user first: only root may change the rest.
        be(None, self.user)?;
        change(&self.groups, self.group, self.user)
    }

    fn go(mut self) -> io::Result<()> {
        self.is_done = true;
        self.again()
    }
}

/// Also when something in between has ended in a way nobody expected.
impl Drop for Back {
    fn drop(&mut self) {
        if !self.is_done {
            let _ = self.again();
        }
    }
}

#[cfg(target_os = "linux")]
fn change(groups: &[Gid], group: Gid, user: Uid) -> io::Result<()> {
    rustix::thread::set_thread_groups(groups)?;
    be(Some(group), user)
}

/// The real and the saved ones stay those of root, or there is no way back.
#[cfg(target_os = "linux")]
fn be(group: Option<Gid>, user: Uid) -> io::Result<()> {
    if let Some(group) = group {
        rustix::thread::set_thread_res_gid(None, group, None)?;
    }
    rustix::thread::set_thread_res_uid(None, user, None)?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn change(_: &[Gid], _: Gid, _: Uid) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(target_os = "linux"))]
fn be(_: Option<Gid>, _: Uid) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
