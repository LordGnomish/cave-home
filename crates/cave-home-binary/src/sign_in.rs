// SPDX-License-Identifier: Apache-2.0
//! The sign-in for the household's devices: a name and a password, in one
//! file in the data folder.
//!
//! No device connects without it. The first start creates the file, every
//! later start reads it, and nothing ever overwrites it: a file that cannot
//! be used stops the start, and the person at the hub decides.
//! cave-home-sign-in, which makes and reads it, says how the file looks, who
//! can read it and where the password comes from.
//!
//! [`FILE_NAME`] is for a person who types the name and the password into the
//! web page of a lamp. That is done once for each device, and a device can try
//! as often as it likes, so the password is long: 24 characters, each drawn
//! evenly from 19, are 101.9 bits.
//!
//! A single device can have its own instead (`src/own_sign_ins.rs`).
//!
//! Whoever has typed another name and another password into their lamps already
//! can put those into the file instead.

use cave_home_sign_in::Purpose;

pub use cave_home_sign_in::SignInError;

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "device-sign-in.txt";

/// The name every device signs in with, unless the household has another one in
/// the file ([`SignIn::name`](cave_home_sign_in::SignIn::name)).
pub const USER_NAME: &str = "home";

/// The devices of the household.
#[derive(Debug, Clone, Copy)]
pub struct Devices;

impl Purpose for Devices {
    const FILE_NAME: &'static str = FILE_NAME;
    const USER_NAME: &'static str = USER_NAME;
    const GROUPS: usize = 6;
    const REMARK: &'static str = "\
The sign-in for the devices in your home.

Type this name and this password, dashes included, into every device that
connects to your home. Small letters and digits only.

You can put a name and a password of your own in their place, the ones that
your devices have already, for example. The password then needs 15 to 64
characters, and blanks and dashes do not count. Your home takes both at its
next start.

Keep this file private. Your home reads it at every start and never
changes it. If you delete it, the next start makes a new sign-in, and
every device needs the new one.";
    const WHOSE: &'static str = "your devices";
    const WHO_NEEDS_IT: &'static str = "your devices then need";
}

/// The name and the password the household's devices sign in with.
pub type SignIn = cave_home_sign_in::SignIn<Devices>;
