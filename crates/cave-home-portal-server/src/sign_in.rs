// SPDX-License-Identifier: Apache-2.0
//! The sign-in for the people of the home: one for all of them, made up by the
//! hub at its first start.
//!
//! cave-home-sign-in, which makes and reads the file, says how it looks and
//! who can read it.
//!
//! # The length of the password
//!
//! It is typed on the small keyboard of a phone, so it is as short as it may
//! be: three groups of four characters. Each character is one of 19, which
//! makes 2.2 million billion passwords, or 51 bits. Nobody can try them
//! anywhere but at the hub, because no file and no page has anything made from
//! the password alone; and the hub looks at two a second at most
//! ([`crate::limits`]). Whoever tries for ten years without a pause finds it
//! with a chance of 1 to 3.5 million. The password for devices is twice as
//! long: the broker does not count tries, and it is typed once for each device.

use cave_home_sign_in::Purpose;

/// The people of the home.
#[derive(Debug, Clone, Copy)]
pub struct People;

impl Purpose for People {
    const FILE_NAME: &'static str = "portal-sign-in.txt";
    const USER_NAME: &'static str = "family";
    const GROUPS: usize = 3;
    const REMARK: &'static str = "\
The sign-in for the people in your home.

Open the page of your home on a phone, a tablet or a computer, and type this
name and this password. You can leave out the dashes, and capital letters are
fine too. Each phone, tablet or computer stays signed in.

Keep this file private. Your home reads it at every start and never changes
it. If you delete it, the next start makes a new sign-in, and everybody has
to sign in again with the new one.";
    const WHOSE: &'static str = "your family";
    const WHO_NEEDS_IT: &'static str = "your family then needs";
}

/// The name and the password the people of the home sign in with.
pub type SignIn = cave_home_sign_in::SignIn<People>;
