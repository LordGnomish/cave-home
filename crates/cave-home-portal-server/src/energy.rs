// SPDX-License-Identifier: Apache-2.0
//! Where the page about the energy of the home gets its numbers.

use cave_home_hub::BoxFuture;
use cave_home_portal::page::{Energies, Time};

/// Whoever knows what the home has made and taken. The Portal asks when somebody
/// opens the page, and only for somebody who is signed in.
pub trait EnergySource: Send + Sync {
    /// Whether the home counts its energy. Without that there is no page, and no
    /// link to it.
    fn is_there(&self) -> bool;

    /// What `time` was until now, `None` if nobody can say it at the moment and
    /// somebody can try again.
    fn energies(&self, time: Time) -> BoxFuture<'_, Option<Energies>>;
}
